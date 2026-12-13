import "./queue-strip.css";
import { BezdnaButton } from "../primitives/button";
import { BezdnaText } from "../primitives/text";
import "../primitives/skeleton";
import { getCoverAccentHex } from "../../core/averagecolor";
import { QueueDragController } from "./queue-drag";
import { queueCardEdges, queueGeometry, queueWindow } from "./queue-geometry";
import { QueueScrollController } from "./queue-scroll";
import { QueueTransitionManager } from "./queue-transitions";

export interface QueueStripItem {
  id: string;
  title: string;
  artist: string;
  image?: string;
  imageKey?: string;
  active: boolean;
  disabled?: boolean;
  loading?: boolean;
}

interface QueueCardEntry {
  index: number;
  frame: HTMLElement;
  button: BezdnaButton;
  image: HTMLImageElement;
  skeleton: HTMLElement;
  title: HTMLElement;
  artist: HTMLElement;
}

export class BezdnaQueueStrip extends HTMLElement {
  playLabel = "Play track";
  private allItems: QueueStripItem[] = [];
  private itemsById = new Map<string, { item: QueueStripItem; index: number }>();
  private readonly artworkAccents = new Map<string, string>();
  private readonly cards = new Map<string, QueueCardEntry>();
  private activeId: string | undefined;
  private resizeObserver: ResizeObserver | null = null;
  private readonly leading = document.createElement("div");
  private readonly trailing = document.createElement("div");
  private renderedStart = -1;
  private renderedEnd = -1;
  private width = 0;
  private padding = 0;
  private gap = 0;
  private step = 0;
  private cardHeight = 0;
  private renderedScroll = -1;

  private readonly transitions = new QueueTransitionManager();

  private readonly scroller: QueueScrollController;
  private readonly drag: QueueDragController;

  constructor() {
    super();
    const getMoved = (): boolean => this.drag.moved;
    const getReducedMotion = (): boolean => this.isReducedMotion();
    this.scroller = new QueueScrollController({
      element: this,
      get isDraggingCard() {
        return getMoved();
      },
      get prefersReducedMotion() {
        return getReducedMotion();
      },
      getGeometry: () => this.geometry,
      getItemCount: () => this.allItems.length,
      getEdgeCards: (direction, count) => {
        const items = direction < 0 ? this.allItems.slice(0, count) : this.allItems.slice(-count);
        if (direction > 0) items.reverse();
        return items.flatMap(({ id }) => this.cards.get(id)?.frame ?? []);
      },
      onRender: () => this.renderWindow(),
      onDestinationChange: () => this.notifyScrollDestination(),
    });
    this.drag = new QueueDragController({
      element: this,
      get prefersReducedMotion() {
        return getReducedMotion();
      },
      getGeometry: () => ({
        width: this.width,
        padding: this.padding,
        gap: this.gap,
        step: this.step,
        cardHeight: this.cardHeight,
      }),
      getItemCount: () => this.allItems.length,
      getItemIdAt: (index) => this.allItems[index]?.id,
      getItemIndex: (id) => this.itemsById.get(id)?.index,
      getCard: (id) => this.cards.get(id),
      getCards: () => this.cards.entries(),
      clampScroll: (position) => this.scroller.clamp(position),
      nearestSlot: (position) => this.scroller.nearestSlot(position),
      cancelScrollForPointer: () => this.scroller.cancelForPointer(),
      cancelTransitions: () => this.transitions.cancelAll(),
      onPanTo: (position) => this.scroller.panTo(position),
      onSettleTo: (position, extraDuration) => this.scroller.settleTo(position, extraDuration),
      onSyncScroll: (position) => this.scroller.syncDirectScroll(position),
      onResetRendered: () => {
        this.scroller.releaseEdgePull();
        this.renderedStart = -1;
      },
      onRender: () => {
        this.renderedScroll = -1;
        this.renderWindow();
      },
      onAnimateChange: (update) => this.animateQueueChange(update),
      onRemove: (id) => {
        this.dispatchEvent(new CustomEvent("queue-remove", { detail: id, bubbles: true }));
      },
      onReorder: (id, targetId) => {
        this.dispatchEvent(
          new CustomEvent("queue-reorder", { detail: { id, targetId }, bubbles: true }),
        );
      },
    });
  }

  private isReducedMotion(): boolean {
    return (
      this.ownerDocument.defaultView?.matchMedia("(prefers-reduced-motion: reduce)").matches ??
      false
    );
  }

  private measure = (): void => {
    const style = getComputedStyle(this);
    const padding = parseFloat(style.paddingLeft) + parseFloat(style.paddingRight);
    const width = Math.max(0, this.clientWidth - padding);
    if (!width) return;
    this.padding = padding;
    const previousStep = this.step;
    const previousScroll = this.renderedScroll < 0 ? this.scrollLeft : this.renderedScroll;
    this.width = width;
    this.gap = parseFloat(style.columnGap) || 0;
    const preferredWidth = parseFloat(style.getPropertyValue("--size-queue-card-width"));
    const { visibleCards, step } = queueGeometry(this.width, this.gap, preferredWidth);
    this.step = step;
    this.cardHeight = parseFloat(style.getPropertyValue("--size-queue-card-height")) || 0;
    this.renderedScroll = -1;
    this.drag.refreshBounds();
    if (this.width > 0 && previousStep > this.gap && step !== previousStep) {
      this.scroller.releaseEdgePull();
      // Preserve the card and fractional offset at the left edge across slot size changes.
      const ratio = step / previousStep;
      const limit = Math.max(0, (this.allItems.length - visibleCards) * step);
      const alignedScroll = Math.round(previousScroll / previousStep) * previousStep;
      const anchor =
        !this.scroller.isAnimating && !this.drag.active
          ? alignedScroll
          : Math.abs(alignedScroll - previousScroll) <= 1
            ? alignedScroll
            : previousScroll;
      const scroll = Math.min(anchor * ratio, limit);
      this.scroller.scaleForStepChange(ratio, limit);
      this.drag.scaleForStepChange(ratio, limit);
      this.renderVisibleWindow(false, scroll);
      this.scrollLeft = scroll;
    }
    this.renderWindow();
    this.dispatchEvent(new CustomEvent("queue-geometry"));
  };

  get geometry(): { width: number; gap: number; step: number } {
    return { width: this.width, gap: this.gap, step: this.step };
  }

  get scrollDestination(): number {
    return this.scroller.destination;
  }

  private notifyScrollDestination(): void {
    this.dispatchEvent(new CustomEvent("queue-scroll-target"));
  }

  connectedCallback(): void {
    this.leading.className = "queue-strip-spacer";
    this.trailing.className = "queue-strip-spacer";
    this.prepend(this.leading);
    this.append(this.trailing);
    this.addEventListener("scroll", this.renderWindow);
    this.addEventListener("wheel", this.handleWheel, { passive: false });
    this.addEventListener("pointerdown", this.drag.pointerDown);
    this.addEventListener("click", this.drag.cancelDragClick, true);
    this.addEventListener("dragstart", this.preventNativeDrag);
    this.resizeObserver = new ResizeObserver(this.measure);
    this.resizeObserver.observe(this);
    this.measure();
  }

  disconnectedCallback(): void {
    this.resizeObserver?.disconnect();
    this.removeEventListener("scroll", this.renderWindow);
    this.removeEventListener("wheel", this.handleWheel);
    this.removeEventListener("pointerdown", this.drag.pointerDown);
    this.removeEventListener("click", this.drag.cancelDragClick, true);
    this.removeEventListener("dragstart", this.preventNativeDrag);
    this.transitions.cancelAll();
    this.drag.stopDrag();
    this.scroller.dispose();
    this.artworkAccents.clear();
    this.renderedStart = -1;
  }

  private preventNativeDrag = (event: Event): void => event.preventDefault();
  handleWheel = (event: WheelEvent): void => this.scroller.handleWheel(event);

  scrollCards(direction: number): void {
    this.scroller.scrollCards(direction);
  }

  scrollToBoundary(direction: -1 | 1): void {
    this.scroller.scrollToBoundary(direction);
  }

  scrollToTrack(index: number): void {
    this.scroller.scrollToTrack(index);
  }

  cancelDrag(): void {
    this.drag.cancelDrag();
  }

  finishDrop(): void {
    this.drag.finishDrop();
  }

  private renderWindow = (): void => this.renderVisibleWindow();

  private renderVisibleWindow(rebuild = false, scroll = this.scrollLeft): void {
    const { width, gap, step } = this.geometry;
    if (!width || step <= 0) return;
    const { start, end } = queueWindow(this.allItems.length, scroll, width, step);
    const changed = start !== this.renderedStart || end !== this.renderedEnd;
    if (!changed && scroll === this.renderedScroll) return;
    this.renderedScroll = scroll;
    const items = changed ? this.allItems.slice(start, end) : null;
    if (items) {
      this.renderCards(items, start, rebuild);
      this.renderedStart = start;
      this.renderedEnd = end;
    }
    this.leading.hidden = start === 0;
    this.leading.style.width = `${Math.max(0, start * step - gap)}px`;
    this.trailing.hidden = end === this.allItems.length;
    this.trailing.style.width = `${Math.max(0, (this.allItems.length - end) * step - gap)}px`;
    const sourceId = this.drag.movedItemId;
    const cardWidth = step - gap;
    const visibleSlots: { id: string | null; shift: number; left: number }[] = [];
    for (let index = start; index < end; index++) {
      const item = this.allItems[index]!;
      if (!this.cards.has(item.id) || item.id === sourceId) continue;
      const shift = sourceId ? (this.drag.shifts.get(item.id) ?? 0) * step : 0;
      visibleSlots.push({ id: item.id, shift, left: index * step + shift - scroll });
    }
    if (sourceId && !this.drag.isRemoving) {
      // The drop slot participates in edge sizing without drawing a second card.
      const targetId = this.drag.targetId;
      const target = targetId === null ? undefined : this.itemsById.get(targetId)?.index;
      if (target !== undefined && target >= start && target < end) {
        visibleSlots.push({ id: null, shift: 0, left: target * step - scroll });
      }
      visibleSlots.sort((a, b) => a.left - b.left);
    } else if (sourceId) {
      visibleSlots.sort((a, b) => a.left - b.left);
    }
    const edges = queueCardEdges(visibleSlots, width, cardWidth, gap);
    for (const [index, { id, shift, left }] of visibleSlots.entries()) {
      if (id === null) continue;
      const card = this.cards.get(id);
      if (!card) continue;
      card.frame.toggleAttribute("data-collapsing", Boolean(sourceId));
      if (sourceId) card.frame.style.transform = `translateX(${shift}px)`;
      else card.frame.style.removeProperty("transform");
      const fullyVisible = !edges || (index >= edges.first && index <= edges.last);
      let offset = 0;
      let paintedWidth = cardWidth;
      let visible = fullyVisible;
      if (edges) {
        const { first, last, leftReveal, rightReveal } = edges;
        if (index === first && first > 0) {
          const extension = edges.left - leftReveal.width - leftReveal.gap;
          offset = -extension;
          paintedWidth += extension;
        }
        if (index === last && last < visibleSlots.length - 1) {
          paintedWidth += edges.right - rightReveal.width - rightReveal.gap;
        }
        if (index === first - 1 && leftReveal.width > 0) {
          offset = -left;
          paintedWidth = leftReveal.width;
          visible = true;
        }
        if (index === last + 1 && rightReveal.width > 0) {
          offset = width - rightReveal.width - left;
          paintedWidth = rightReveal.width;
          visible = true;
        }
      }
      card.frame.style.visibility = visible ? "" : "hidden";
      card.button.tabStop = fullyVisible && left >= -1 && left + cardWidth <= width + 1;
      const resize = paintedWidth - cardWidth;
      // Compensating margins preserve the virtual slot pitch as the visible card resizes.
      card.frame.style.flexBasis = `${paintedWidth}px`;
      const reveal = visible && !fullyVisible ? Math.min(1, paintedWidth / gap) : 1;
      card.frame.style.opacity = reveal < 1 ? String(reveal) : "";
      card.frame.style.marginInlineStart = offset ? `${offset}px` : "";
      card.frame.style.marginInlineEnd = resize || offset ? `${-resize - offset}px` : "";
    }
    if (items)
      this.dispatchEvent(
        new CustomEvent("queue-visible", { detail: items.map((item) => item.id) }),
      );
  }

  private animateQueueChange(update: (rebuild?: boolean) => void, rebuild = false): void {
    this.transitions.animateChange(
      {
        element: this,
        width: this.width,
        prefersReducedMotion:
          this.ownerDocument.defaultView?.matchMedia("(prefers-reduced-motion: reduce)").matches ??
          false,
        getCards: () => this.cards.entries(),
        getCardFrame: (id) => this.cards.get(id)?.frame,
      },
      update,
      rebuild,
    );
  }

  set items(items: QueueStripItem[]) {
    this.setItems(items);
  }

  setItems(items: QueueStripItem[], shuffle = false): void {
    const changed =
      items.length !== this.allItems.length ||
      items.some((item, index) => item.id !== this.allItems[index]?.id);
    if (changed) this.scroller.releaseEdgePull();
    const update = (rebuild = false): void => {
      if (changed && this.drag.dropPending) this.drag.stopDrag(false);
      this.updateItems(items, rebuild);
    };
    if (changed && (!this.drag.active || this.drag.dropPending))
      this.animateQueueChange(update, shuffle);
    else update();
  }

  private updateItems(items: QueueStripItem[], rebuild: boolean): void {
    const active = items.findIndex((item) => item.active);
    const activeId = items[active]?.id;
    this.allItems = items;
    this.itemsById = new Map(items.map((item, index) => [item.id, { item, index }]));
    const draggedId = this.drag.draggedItemId;
    if (draggedId) this.drag.handleItemsUpdated(this.itemsById.has(draggedId));
    this.renderedStart = -1;
    this.hidden = items.length === 0;
    if (items.length === 0) {
      this.renderCards([]);
      this.activeId = undefined;
      this.dispatchEvent(new CustomEvent("queue-visible", { detail: [] }));
      return;
    }
    if (activeId && activeId !== this.activeId) {
      this.scroller.scrollActiveIntoView(active, items.length);
    }
    this.activeId = activeId;
    this.renderVisibleWindow(rebuild);
  }

  updateArtwork(id: string, url?: string): void {
    const card = this.cards.get(id);
    if (!card) return;
    card.skeleton.hidden = true;
    if (url) {
      if (card.image.getAttribute("src") !== url) card.image.src = url;
      card.image.hidden = false;
    } else {
      card.image.hidden = true;
      card.image.removeAttribute("src");
      this.applyCardAccent(card.frame);
    }
  }

  private applyCardAccent(frame: HTMLElement, accent = ""): void {
    frame.style.setProperty("--color-cover-accent", accent);
    frame.toggleAttribute("data-accented", Boolean(accent));
  }

  private renderCards(items: QueueStripItem[], start = 0, rebuild = false): void {
    const ids = new Set(items.map((item) => item.id));
    for (const [id, card] of this.cards) {
      const replacedByShuffle = rebuild && items[card.index - start]?.id !== id;
      if ((replacedByShuffle || !ids.has(id)) && id !== this.drag.movedItemId) {
        card.frame.remove();
        this.cards.delete(id);
        this.drag.shifts.delete(id);
      }
    }
    if (this.drag.draggedItemId && !ids.has(this.drag.draggedItemId)) this.drag.dragSlot.remove();
    let next = this.leading.nextElementSibling;
    let index = start;
    for (const item of items) {
      let existing = this.cards.get(item.id);
      if (!existing) {
        const card = this.ownerDocument.createElement("div");
        card.className = "queue-strip-card";
        card.dataset.entryId = item.id;
        const image = this.ownerDocument.createElement("img");
        image.className = "queue-strip-image";
        image.alt = "";
        image.addEventListener("load", () => {
          const current = this.itemsById.get(item.id)?.item;
          const key = current?.imageKey;
          const url = current?.image;
          if (!key || !url || image.getAttribute("src") !== url) return;
          const cached = this.artworkAccents.get(key);
          if (cached) {
            this.applyCardAccent(card, cached);
            return;
          }
          void getCoverAccentHex(image)
            .then((accent) => {
              const latest = this.itemsById.get(item.id)?.item;
              if (latest?.image !== url || latest.imageKey !== key) return;
              this.artworkAccents.set(key, accent);
              if (this.artworkAccents.size > 128) {
                const oldest = this.artworkAccents.keys().next().value;
                if (oldest) this.artworkAccents.delete(oldest);
              }
              const currentCard = this.cards.get(item.id);
              if (currentCard) this.applyCardAccent(currentCard.frame, accent);
            })
            .catch(() => {});
        });
        const details = this.ownerDocument.createElement("div");
        details.className = "queue-strip-details";
        const title = this.ownerDocument.createElement("div");
        title.className = "queue-strip-title";
        const titleText = new BezdnaText();
        titleText.variant = "interface-title";
        title.append(titleText);
        const artist = this.ownerDocument.createElement("span");
        artist.className = "queue-strip-artist";
        details.append(title, artist);
        const button = new BezdnaButton();
        button.variant = "queue";
        button.tooltipAbove = true;
        button.content = [details];
        button.addEventListener("click", () => {
          this.dispatchEvent(new CustomEvent("queue-select", { detail: item.id, bubbles: true }));
        });
        const skeleton = this.ownerDocument.createElement("bezdna-skeleton");
        skeleton.className = "queue-strip-skeleton";
        card.append(skeleton, image, button);
        existing = { index, frame: card, button, image, skeleton, title, artist };
        this.cards.set(item.id, existing);
      }
      existing.index = index++;
      existing.frame.toggleAttribute("data-active", item.active);
      existing.skeleton.hidden = !item.loading;
      const accent = item.imageKey ? this.artworkAccents.get(item.imageKey) : undefined;
      this.applyCardAccent(existing.frame, accent);
      existing.button.label = this.playLabel;
      existing.button.disabled = Boolean(item.disabled);
      const titleText = existing.title.firstElementChild as BezdnaText;
      if (titleText.textContent !== item.title) titleText.value = item.title;
      existing.artist.textContent = item.artist;
      if (item.image) {
        if (existing.image.getAttribute("src") !== item.image) existing.image.src = item.image;
        existing.image.hidden = false;
      } else {
        existing.image.hidden = true;
        existing.image.removeAttribute("src");
      }
      const slot = item.id === this.drag.movedItemId ? this.drag.dragSlot : existing.frame;
      if (slot === this.drag.dragSlot) {
        slot.className = "queue-strip-drag-slot";
      }
      if (next !== slot) this.insertBefore(slot, next ?? this.trailing);
      next = slot.nextElementSibling;
    }
    this.hidden = items.length === 0;
  }
}

customElements.define("bezdna-queue-strip", BezdnaQueueStrip);
