import "./queue-strip.css";
import { BezdnaButton } from "../primitives/button";
import { BezdnaText } from "../primitives/text";
import { dominantWheelDelta } from "../primitives/wheel";
import { getCoverAccentHex } from "../../core/averagecolor";
import {
  queueEdgeReveal,
  queueEdges,
  queueFlingPosition,
  queueGeometry,
  queueSnapPosition,
  queueWindow,
  scrollInterpolation,
} from "./queue-geometry";

const removeThreshold = 48;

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

export class BezdnaQueueStrip extends HTMLElement {
  playLabel = "Play track";
  private allItems: QueueStripItem[] = [];
  private itemsById = new Map<string, QueueStripItem>();
  private readonly artworkAccents = new Map<string, string>();
  private activeId: string | undefined;
  private resizeObserver: ResizeObserver | null = null;
  private drag: {
    id: number;
    x: number;
    y: number;
    itemId: string | null;
    targetId: string | null;
    scroll: number;
    moved: boolean;
    lastX: number;
    lastMovement: number;
    velocity: number;
  } | null = null;
  private readonly leading = document.createElement("div");
  private readonly trailing = document.createElement("div");
  private suppressClick = false;
  private targetScroll = 0;
  private frame = 0;
  private wheelIdle = 0;
  private renderedStart = -1;
  private renderedEnd = -1;
  private width = 0;
  private gap = 0;
  private step = 0;
  private lastFrame = 0;
  private renderedScroll = -1;
  private settling: { from: number; start: number | null; duration: number } | null = null;

  private measure = (): void => {
    const style = getComputedStyle(this);
    const padding = parseFloat(style.paddingLeft) + parseFloat(style.paddingRight);
    this.width = Math.max(0, this.clientWidth - padding);
    this.gap = parseFloat(style.columnGap) || 0;
    this.step = queueGeometry(this.width, this.gap).step;
    this.renderedScroll = -1;
    this.renderWindow();
    this.dispatchEvent(new CustomEvent("queue-geometry"));
  };

  get geometry(): { width: number; gap: number; step: number } {
    return { width: this.width, gap: this.gap, step: this.step };
  }

  connectedCallback(): void {
    this.leading.className = "queue-strip-spacer";
    this.trailing.className = "queue-strip-spacer";
    this.prepend(this.leading);
    this.append(this.trailing);
    this.addEventListener("scroll", this.renderWindow);
    this.addEventListener("wheel", this.handleWheel, { passive: false });
    this.addEventListener("pointerdown", this.pointerDown);
    this.addEventListener("click", this.cancelDragClick, true);
    this.addEventListener("dragstart", this.preventNativeDrag);
    this.resizeObserver = new ResizeObserver(this.measure);
    this.resizeObserver.observe(this);
    this.measure();
  }

  disconnectedCallback(): void {
    this.resizeObserver?.disconnect();
    this.removeEventListener("scroll", this.renderWindow);
    this.removeEventListener("wheel", this.handleWheel);
    this.removeEventListener("pointerdown", this.pointerDown);
    this.removeEventListener("click", this.cancelDragClick, true);
    this.removeEventListener("dragstart", this.preventNativeDrag);
    this.stopDrag();
    window.clearTimeout(this.wheelIdle);
    this.wheelIdle = 0;
    this.artworkAccents.clear();
    cancelAnimationFrame(this.frame);
    this.frame = 0;
    this.lastFrame = 0;
    this.renderedStart = -1;
    this.settling = null;
  }

  private preventNativeDrag = (event: Event): void => event.preventDefault();
  handleWheel = (event: WheelEvent): void => {
    const delta = dominantWheelDelta(event);
    if (!delta || this.scrollWidth <= this.clientWidth) return;
    event.preventDefault();
    if (this.drag?.moved) return;
    const continuing = this.wheelIdle !== 0;
    const current = continuing && this.frame ? this.targetScroll : this.scrollLeft;
    const unit =
      event.deltaMode === WheelEvent.DOM_DELTA_LINE
        ? this.step / 3
        : event.deltaMode === WheelEvent.DOM_DELTA_PAGE
          ? this.width
          : 1;
    this.settling = null;
    this.targetScroll = this.clampScroll(current + delta * unit);
    if (!this.frame) this.frame = requestAnimationFrame(this.animateScroll);
    window.clearTimeout(this.wheelIdle);
    this.wheelIdle = window.setTimeout(() => {
      this.wheelIdle = 0;
      if (this.step <= 0) return;
      this.targetScroll = this.clampScroll(Math.round(this.targetScroll / this.step) * this.step);
      this.settleScroll();
    }, 80);
  };

  private clampScroll(position: number): number {
    return Math.max(0, Math.min(this.scrollWidth - this.clientWidth, position));
  }

  scrollCards(direction: number): void {
    const step = this.step;
    if (step <= 0) return;
    window.clearTimeout(this.wheelIdle);
    this.wheelIdle = 0;
    const current = this.frame ? this.targetScroll : this.scrollLeft;
    this.settling = null;
    this.targetScroll = this.clampScroll((Math.round(current / step) + direction) * step);
    this.settleScroll();
  }

  scrollToTrack(index: number): void {
    if (index < 0 || index >= this.allItems.length) return;
    const { gap, width, step } = this.geometry;
    if (step <= 0) return;
    window.clearTimeout(this.wheelIdle);
    this.wheelIdle = 0;
    const center = index * step + (step - gap) / 2;
    this.settling = null;
    this.targetScroll = this.clampScroll(center - width / 2);
    if (!this.frame) this.frame = requestAnimationFrame(this.animateScroll);
  }
  private cancelDragClick = (event: MouseEvent): void => {
    if (!this.suppressClick) return;
    this.suppressClick = false;
    event.preventDefault();
    event.stopImmediatePropagation();
  };
  private pointerDown = (event: PointerEvent): void => {
    if (this.drag || event.pointerType !== "mouse" || (event.button !== 0 && event.button !== 1))
      return;
    if (event.button === 1) event.preventDefault();
    window.clearTimeout(this.wheelIdle);
    this.wheelIdle = 0;
    this.suppressClick = false;
    cancelAnimationFrame(this.frame);
    this.frame = 0;
    this.lastFrame = 0;
    this.settling = null;
    this.drag = {
      id: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      itemId:
        event.button === 0 && event.target instanceof Element
          ? (event.target.closest<HTMLElement>(".queue-strip-card")?.dataset.entryId ?? null)
          : null,
      targetId: null,
      scroll: this.scrollLeft,
      moved: false,
      lastX: event.clientX,
      lastMovement: event.timeStamp,
      velocity: 0,
    };
    window.addEventListener("pointermove", this.pointerMove);
    window.addEventListener("pointerup", this.pointerUp);
    window.addEventListener("pointercancel", this.pointerUp);
  };
  private pointerMove = (event: PointerEvent): void => {
    const drag = this.drag;
    if (!drag || drag.id !== event.pointerId) return;
    const delta = event.clientX - drag.x;
    const vertical = event.clientY - drag.y;
    if (!drag.moved && Math.hypot(delta, vertical) < 5) return;
    if (!drag.moved) {
      this.setPointerCapture(event.pointerId);
      drag.moved = true;
      this.setAttribute("data-dragging", "");
      if (!drag.itemId) {
        for (const card of this.cards.values()) card.button.setAttribute("data-queue-dragging", "");
      }
    }
    if (drag.itemId) {
      const card = this.cards.get(drag.itemId);
      if (!card || this.step <= 0) return;
      const from = card.index;
      const removing = vertical <= -removeThreshold;
      const target = Math.max(
        0,
        Math.min(this.allItems.length - 1, from + Math.round(delta / this.step)),
      );
      drag.targetId = this.allItems[target]?.id ?? drag.itemId;
      this.toggleAttribute("data-removing", removing);
      this.setAttribute("data-card-dragging", "");
      card.frame.toggleAttribute("data-removing", removing);
      card.frame.setAttribute("data-lifted", "");
      for (const sibling of this.cards.values()) {
        const { index } = sibling;
        sibling.frame.toggleAttribute(
          "data-shifted",
          removing ? index > from : index > from && index <= target,
        );
        sibling.frame.toggleAttribute(
          "data-shifted-right",
          !removing && index < from && index >= target,
        );
      }
      card.frame.style.translate = `${delta}px ${Math.min(0, Math.max(-72, vertical * 0.7))}px`;
      event.preventDefault();
      return;
    }
    const movement = drag.lastX - event.clientX;
    if (movement) {
      const elapsed = event.timeStamp - drag.lastMovement;
      const speed = movement / Math.max(8, elapsed);
      drag.velocity =
        elapsed < 80 && Math.sign(speed) === Math.sign(drag.velocity)
          ? drag.velocity * 0.3 + speed * 0.7
          : speed;
      drag.lastX = event.clientX;
      drag.lastMovement = event.timeStamp;
    }
    this.targetScroll = this.clampScroll(drag.scroll - delta);
    if (!this.frame) this.frame = requestAnimationFrame(this.animateScroll);
    event.preventDefault();
  };
  private animateScroll = (now: number): void => {
    this.targetScroll = this.clampScroll(this.targetScroll);
    const settling = this.settling;
    if (settling) {
      settling.start ??= now;
      const progress = Math.min(1, (now - settling.start) / settling.duration);
      const eased = 1 - (1 - progress) ** 2;
      this.scrollLeft = settling.from + (this.targetScroll - settling.from) * eased;
      this.renderWindow();
      if (progress < 1) {
        this.frame = requestAnimationFrame(this.animateScroll);
      } else {
        this.settling = null;
        this.frame = 0;
      }
      return;
    }
    const distance = this.targetScroll - this.scrollLeft;
    const previous = this.scrollLeft;
    const elapsed = this.lastFrame ? Math.min(now - this.lastFrame, 100) : 1000 / 60;
    this.lastFrame = now;
    this.scrollLeft +=
      Math.abs(distance) < 0.5 ? distance : distance * scrollInterpolation(elapsed);
    this.renderWindow();
    this.frame =
      Math.abs(distance) < 0.5 || this.scrollLeft === previous
        ? 0
        : requestAnimationFrame(this.animateScroll);
    if (!this.frame) this.lastFrame = 0;
  };
  private pointerUp = (event: PointerEvent): void => {
    if (!this.drag || event.pointerId !== this.drag.id) return;
    this.suppressClick = this.drag.moved && event.button === 0;
    if (this.drag.moved && this.drag.itemId) {
      const id = this.drag.itemId;
      const remove = event.type === "pointerup" && event.clientY - this.drag.y <= -removeThreshold;
      const targetId = this.drag.targetId;
      if (this.hasPointerCapture(event.pointerId)) this.releasePointerCapture(event.pointerId);
      this.stopDrag();
      if (remove && id && this.itemsById.has(id)) {
        this.dispatchEvent(new CustomEvent("queue-remove", { detail: id, bubbles: true }));
      } else if (event.type === "pointerup" && id && targetId && id !== targetId) {
        this.dispatchEvent(
          new CustomEvent("queue-reorder", { detail: { id, targetId }, bubbles: true }),
        );
      }
      return;
    }
    if (this.drag.moved && event.type === "pointerup" && this.step > 0) {
      const { step } = this;
      const scroll = this.scrollLeft;
      const direction = Math.sign(this.targetScroll - this.drag.scroll);
      const fling = this.prefersReducedMotion()
        ? null
        : queueFlingPosition(
            this.targetScroll,
            step,
            this.drag.velocity,
            Math.max(0, event.timeStamp - this.drag.lastMovement),
          );
      this.targetScroll = this.clampScroll(
        fling ??
          queueSnapPosition(this.allItems.length, scroll, this.width, step, this.gap, direction),
      );
      const travel = Math.abs(this.targetScroll - scroll);
      this.settleScroll(fling === null ? 0 : Math.min(240, (travel / step) * 70));
    }
    if (this.hasPointerCapture(event.pointerId)) this.releasePointerCapture(event.pointerId);
    this.stopDrag();
  };
  private prefersReducedMotion(): boolean {
    return (
      this.ownerDocument.defaultView?.matchMedia("(prefers-reduced-motion: reduce)").matches ??
      false
    );
  }

  private settleScroll(extraDuration = 0): void {
    const cssDuration = getComputedStyle(this).getPropertyValue("--motion-interaction").trim();
    const duration = parseFloat(cssDuration) * (cssDuration.endsWith("ms") ? 1 : 1000);
    this.settling =
      !this.prefersReducedMotion() && duration > 0
        ? { from: this.scrollLeft, start: null, duration: duration + extraDuration }
        : null;
    this.lastFrame = 0;
    if (!this.frame) this.frame = requestAnimationFrame(this.animateScroll);
  }

  private stopDrag(): void {
    this.drag = null;
    this.removeAttribute("data-dragging");
    this.removeAttribute("data-removing");
    this.removeAttribute("data-card-dragging");
    for (const card of this.cards.values()) {
      card.button.removeAttribute("data-queue-dragging");
      card.frame.removeAttribute("data-removing");
      card.frame.removeAttribute("data-shifted");
      card.frame.removeAttribute("data-shifted-right");
      card.frame.removeAttribute("data-lifted");
      card.frame.style.removeProperty("translate");
    }
    window.removeEventListener("pointermove", this.pointerMove);
    window.removeEventListener("pointerup", this.pointerUp);
    window.removeEventListener("pointercancel", this.pointerUp);
  }

  private renderWindow = (): void => {
    const { width, gap, step } = this.geometry;
    if (!width || step <= 0) return;
    const scroll = this.scrollLeft;
    const { start, end } = queueWindow(this.allItems.length, scroll, width, step);
    const changed = start !== this.renderedStart || end !== this.renderedEnd;
    if (!changed && scroll === this.renderedScroll) return;
    this.renderedScroll = scroll;
    const items = changed ? this.allItems.slice(start, end) : null;
    if (items) {
      this.renderCards(items, start);
      this.renderedStart = start;
      this.renderedEnd = end;
    }
    this.leading.hidden = start === 0;
    this.leading.style.width = `${Math.max(0, start * step - gap)}px`;
    this.trailing.hidden = end === this.allItems.length;
    this.trailing.style.width = `${Math.max(0, (this.allItems.length - end) * step - gap)}px`;
    const edges = queueEdges(this.allItems.length, scroll, width, step, gap);
    const leftReveal = edges && queueEdgeReveal(edges.left, edges.cardWidth, gap);
    const rightReveal = edges && queueEdgeReveal(edges.right, edges.cardWidth, gap);
    const cardWidth = step - gap;
    for (let index = start; index < end; index++) {
      const item = this.allItems[index]!;
      const card = this.cards.get(item.id);
      if (!card) continue;
      const left = index * step - scroll;
      const fullyVisible = !edges || (index >= edges.first && index <= edges.last);
      let offset = 0;
      let paintedWidth = cardWidth;
      let visible = fullyVisible;
      if (edges && leftReveal && rightReveal) {
        if (index === edges.first && edges.first > 0) {
          const extension = edges.left - leftReveal.width - leftReveal.gap;
          offset = -extension;
          paintedWidth += extension;
        }
        if (index === edges.last && edges.last < this.allItems.length - 1) {
          paintedWidth += edges.right - rightReveal.width - rightReveal.gap;
        }
        if (index === edges.first - 1 && leftReveal.width > 0) {
          offset = -left;
          paintedWidth = leftReveal.width;
          visible = true;
        }
        if (index === edges.last + 1 && rightReveal.width > 0) {
          offset = width - rightReveal.width - left;
          paintedWidth = rightReveal.width;
          visible = true;
        }
      }
      card.frame.style.visibility = visible ? "" : "hidden";
      card.button.tabStop = fullyVisible && left >= -1 && left + cardWidth <= width + 1;
      const resize = paintedWidth - cardWidth;
      // Compensating margins preserve the virtual slot pitch as the visible card resizes.
      card.frame.style.flexBasis = resize ? `${paintedWidth}px` : "";
      const reveal = visible && !fullyVisible ? Math.min(1, paintedWidth / gap) : 1;
      card.frame.style.opacity = reveal < 1 ? String(reveal) : "";
      card.frame.style.marginInlineStart = offset ? `${offset}px` : "";
      card.frame.style.marginInlineEnd = resize || offset ? `${-resize - offset}px` : "";
    }
    if (items)
      this.dispatchEvent(
        new CustomEvent("queue-visible", { detail: items.map((item) => item.id) }),
      );
  };
  private readonly cards = new Map<
    string,
    {
      index: number;
      frame: HTMLElement;
      button: BezdnaButton;
      image: HTMLImageElement;
      skeleton: HTMLElement;
      title: HTMLElement;
      artist: HTMLElement;
    }
  >();

  set items(items: QueueStripItem[]) {
    const active = items.findIndex((item) => item.active);
    const activeId = items[active]?.id;
    this.allItems = items;
    this.itemsById = new Map(items.map((item) => [item.id, item]));
    this.renderedStart = -1;
    this.hidden = items.length === 0;
    if (items.length === 0) {
      this.renderCards([]);
      this.activeId = undefined;
      this.dispatchEvent(new CustomEvent("queue-visible", { detail: [] }));
      return;
    }
    if (activeId && activeId !== this.activeId && this.clientWidth) {
      const { gap, step } = this.geometry;
      const desiredRight = Math.min(items.length - 1, active + 1);
      const visibleRight = this.scrollLeft + this.clientWidth;
      if (
        step > 0 &&
        ((desiredRight + 1) * step - gap > visibleRight || active * step < this.scrollLeft)
      ) {
        this.settling = null;
        this.targetScroll = Math.max(0, (desiredRight - 5) * step);
        if (!this.frame) this.frame = requestAnimationFrame(this.animateScroll);
      }
    }
    this.activeId = activeId;
    this.renderWindow();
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
      card.title.style.removeProperty("color");
    }
  }

  private renderCards(items: QueueStripItem[], start = 0): void {
    const ids = new Set(items.map((item) => item.id));
    for (const [id, card] of this.cards) {
      if (!ids.has(id)) {
        card.frame.remove();
        this.cards.delete(id);
      }
    }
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
          const current = this.itemsById.get(item.id);
          const key = current?.imageKey;
          const url = current?.image;
          if (!key || !url || image.getAttribute("src") !== url) return;
          const cached = this.artworkAccents.get(key);
          if (cached) {
            title.style.color = cached;
            return;
          }
          void getCoverAccentHex(image)
            .then((accent) => {
              if (this.itemsById.get(item.id)?.image !== url) return;
              this.artworkAccents.set(key, accent);
              if (this.artworkAccents.size > 128) {
                const oldest = this.artworkAccents.keys().next().value;
                if (oldest) this.artworkAccents.delete(oldest);
              }
              title.style.color = accent;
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
      existing.button.toggleAttribute(
        "data-queue-dragging",
        Boolean(this.drag?.moved && !this.drag.itemId),
      );
      existing.skeleton.hidden = !item.loading;
      existing.title.style.color = (item.imageKey && this.artworkAccents.get(item.imageKey)) || "";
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
      if (next !== existing.frame) {
        this.insertBefore(existing.frame, next ?? this.trailing);
      }
      next = existing.frame.nextElementSibling;
    }
    this.hidden = items.length === 0;
  }
}

customElements.define("bezdna-queue-strip", BezdnaQueueStrip);
