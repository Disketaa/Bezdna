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
    pointerX: number;
    pointerY: number;
  } | null = null;
  private readonly leading = document.createElement("div");
  private readonly dragSlot = document.createElement("div");
  private readonly trailing = document.createElement("div");
  private suppressClick = false;
  private targetScroll = 0;
  private frame = 0;
  private wheelIdle = 0;
  private wheelMotion: { position: number; velocity: number } | null = null;
  private edgeFrame = 0;
  private edgeTime = 0;
  private collapse = 0;
  private removalAnimation: Animation | null = null;
  private readonly dragShifts = new Map<string, number>();
  private renderedStart = -1;
  private renderedEnd = -1;
  private width = 0;
  private gap = 0;
  private step = 0;
  private cardHeight = 0;
  private lastFrame = 0;
  private renderedScroll = -1;
  private settling: { from: number; start: number | null; duration: number } | null = null;

  private measure = (): void => {
    const style = getComputedStyle(this);
    const padding = parseFloat(style.paddingLeft) + parseFloat(style.paddingRight);
    this.width = Math.max(0, this.clientWidth - padding);
    this.gap = parseFloat(style.columnGap) || 0;
    this.step = queueGeometry(this.width, this.gap).step;
    this.cardHeight = parseFloat(style.getPropertyValue("--size-queue-card-height")) || 0;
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
    this.removalAnimation?.cancel();
    this.removalAnimation = null;
    this.stopDrag();
    window.clearTimeout(this.wheelIdle);
    this.wheelIdle = 0;
    this.removeAttribute("data-wheel-scrolling");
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
    if (!this.hasAttribute("data-wheel-scrolling")) {
      this.wheelMotion = { position: this.scrollLeft, velocity: 0 };
      this.lastFrame = 0;
    }
    this.setAttribute("data-wheel-scrolling", "");
    const continuing = this.wheelIdle !== 0;
    const current = continuing ? this.targetScroll : this.scrollLeft;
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
      if (this.step <= 0) {
        this.removeAttribute("data-wheel-scrolling");
        return;
      }
      this.targetScroll = this.clampScroll(Math.round(this.targetScroll / this.step) * this.step);
      if (!this.frame) this.frame = requestAnimationFrame(this.animateScroll);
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
    this.removeAttribute("data-wheel-scrolling");
    const current = this.frame ? this.targetScroll : this.scrollLeft;
    this.settling = null;
    this.targetScroll = this.clampScroll((Math.round(current / step) + direction) * step);
    this.settleScroll();
  }

  scrollToBoundary(direction: -1 | 1): void {
    window.clearTimeout(this.wheelIdle);
    this.wheelIdle = 0;
    this.removeAttribute("data-wheel-scrolling");
    this.targetScroll = direction < 0 ? 0 : this.clampScroll(this.scrollWidth);
    this.settleScroll();
  }

  scrollToTrack(index: number): void {
    if (index < 0 || index >= this.allItems.length || this.step <= 0) return;
    window.clearTimeout(this.wheelIdle);
    this.wheelIdle = 0;
    this.removeAttribute("data-wheel-scrolling");
    const { gap, step, width } = this.geometry;
    const center = index * step + (step - gap) / 2;
    const nearestSlot = Math.round((center - width / 2) / step);
    this.targetScroll = this.clampScroll(nearestSlot * step);
    this.settleScroll();
  }

  private cancelDragClick = (event: MouseEvent): void => {
    if (!this.suppressClick) return;
    this.suppressClick = false;
    event.preventDefault();
    event.stopImmediatePropagation();
  };
  private pointerDown = (event: PointerEvent): void => {
    if (this.removalAnimation || this.drag || event.pointerType !== "mouse" || (event.button !== 0 && event.button !== 1))
      return;
    if (
      event.button === 0 &&
      (!(event.target instanceof Element) || !event.target.closest(".queue-strip-card"))
    )
      return;
    if (event.button === 1) event.preventDefault();
    this.removeAttribute("data-wheel-scrolling");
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
      pointerX: event.clientX,
      pointerY: event.clientY,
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
      drag.pointerX = event.clientX;
      drag.pointerY = event.clientY;
      if (!this.edgeFrame) {
        this.updateCardDrag();
        this.edgeFrame = requestAnimationFrame(this.scrollDragEdge);
      }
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
  private updateCardDrag(): void {
    const drag = this.drag;
    if (!drag?.itemId) return;
    const delta = drag.pointerX - drag.x;
    const vertical = drag.pointerY - drag.y;
    const card = this.cards.get(drag.itemId);
    if (!card || this.step <= 0) return;
    const from = this.allItems.findIndex((item) => item.id === drag.itemId);
    if (from < 0) return;
    if (!card.frame.hasAttribute("data-lifted")) {
      this.dragSlot.className = "queue-strip-drag-slot";
      card.frame.before(this.dragSlot);
      this.append(card.frame);
    }
    const inset = (this.clientWidth - this.width) / 2;
    card.frame.style.left = `${from * this.step + inset}px`;
    card.frame.style.width = `${this.step - this.gap}px`;
    card.frame.style.removeProperty("visibility");
    card.frame.style.removeProperty("opacity");
    card.frame.style.removeProperty("margin-inline-start");
    card.frame.style.removeProperty("margin-inline-end");
    const slotWidth = (this.step - this.gap) * (1 - this.collapse);
    this.dragSlot.style.flexBasis = `${slotWidth}px`;
    this.dragSlot.style.marginInlineEnd = `${this.step - this.gap - slotWidth}px`;
    const removing = vertical <= -removeThreshold;
    const target = Math.max(
      0,
      Math.min(
        this.allItems.length - 1,
        from + Math.round((delta + this.scrollLeft - drag.scroll) / this.step),
      ),
    );
    drag.targetId = this.allItems[target]?.id ?? drag.itemId;
    this.toggleAttribute("data-removing", removing);
    this.setAttribute("data-card-dragging", "");
    card.frame.toggleAttribute("data-removing", removing);
    card.frame.setAttribute("data-lifted", "");
    const origin = from * this.step - this.scrollLeft;
    const position = Math.max(
      0,
      Math.min(this.width - this.step + this.gap, origin + delta + this.scrollLeft - drag.scroll),
    );
    const maxLift = this.cardHeight + this.gap;
    const lift = Math.min(0, Math.max(-maxLift, vertical * 0.7));
    card.frame.style.translate = `${position - origin}px ${lift}px`;
    this.renderedScroll = -1;
    this.renderWindow();
  }

  private scrollDragEdge = (now: number): void => {
    this.edgeFrame = 0;
    const drag = this.drag;
    if (!drag?.moved || !drag.itemId) return;
    const rect = this.getBoundingClientRect();
    const inset = (this.clientWidth - this.width) / 2;
    const left = rect.left + inset;
    const right = left + this.width;
    const zone = this.step / 2;
    const edge =
      drag.pointerX < left + zone
        ? -Math.min(1, (left + zone - drag.pointerX) / zone)
        : Math.max(0, Math.min(1, (drag.pointerX - right + zone) / zone));
    const elapsed = this.edgeTime ? Math.min(32, now - this.edgeTime) : 1000 / 60;
    this.edgeTime = now;
    const goal = drag.pointerY - drag.y <= -removeThreshold ? 1 : 0;
    this.collapse += (goal - this.collapse) * scrollInterpolation(elapsed);
    if (Math.abs(goal - this.collapse) < 0.001) this.collapse = goal;
    const source = this.allItems.findIndex((item) => item.id === drag.itemId);
    const target = this.allItems.findIndex((item) => item.id === drag.targetId);
    for (const [id, card] of this.cards) {
      const index = card.index;
      const reorder =
        index > source && index <= target ? -1 : index < source && index >= target ? 1 : 0;
      const removed = index > source ? -1 : 0;
      const desired = reorder * (1 - this.collapse) + removed * this.collapse;
      const current = this.dragShifts.get(id) ?? 0;
      const next = current + (desired - current) * scrollInterpolation(elapsed);
      this.dragShifts.set(id, Math.abs(next - desired) < 0.001 ? desired : next);
    }
    if (drag.pointerY - drag.y > -removeThreshold && edge) {
      this.scrollLeft = this.clampScroll(this.scrollLeft + (edge * this.step * elapsed) / 120);
      this.targetScroll = this.scrollLeft;
    }
    this.updateCardDrag();
    this.edgeFrame = requestAnimationFrame(this.scrollDragEdge);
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
        if (!this.wheelIdle) this.removeAttribute("data-wheel-scrolling");
      }
      return;
    }
    const elapsed = this.lastFrame ? Math.min(now - this.lastFrame, 32) : 1000 / 60;
    this.lastFrame = now;
    const wheel = this.hasAttribute("data-wheel-scrolling") ? this.wheelMotion : null;
    if (wheel) {
      // Preserve velocity when the wheel changes the target so snapping cannot restart the motion.
      const offset = wheel.position - this.targetScroll;
      const response = 48;
      const decay = Math.exp(-elapsed / response);
      const slope = wheel.velocity + offset / response;
      wheel.position = this.targetScroll + (offset + slope * elapsed) * decay;
      wheel.velocity = (wheel.velocity - (slope * elapsed) / response) * decay;
      const settled =
        Math.abs(wheel.position - this.targetScroll) < 0.5 && Math.abs(wheel.velocity) < 0.01;
      this.scrollLeft = settled ? this.targetScroll : wheel.position;
      this.renderWindow();
      if (!settled) {
        this.frame = requestAnimationFrame(this.animateScroll);
      } else {
        this.frame = 0;
        this.lastFrame = 0;
        if (!this.wheelIdle) this.removeAttribute("data-wheel-scrolling");
      }
      return;
    }
    const distance = this.targetScroll - this.scrollLeft;
    const previous = this.scrollLeft;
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
      if (remove && this.itemsById.has(id) && !this.prefersReducedMotion()) {
        const card = this.cards.get(id);
        if (card) {
          cancelAnimationFrame(this.edgeFrame);
          this.edgeFrame = 0;
          const animation = card.frame.animate(
            [{ opacity: 1, scale: "1" }, { opacity: 0, scale: "0.9" }],
            { duration: 180, easing: "ease-out", fill: "forwards" },
          );
          this.removalAnimation = animation;
          void animation.finished.then(() => {
            if (this.removalAnimation !== animation) return;
            this.removalAnimation = null;
            this.stopDrag();
            this.dispatchEvent(new CustomEvent("queue-remove", { detail: id, bubbles: true }));
          }).catch(() => {});
          return;
        }
      }
      this.stopDrag();
      if (remove && this.itemsById.has(id)) {
        this.dispatchEvent(new CustomEvent("queue-remove", { detail: id, bubbles: true }));
      } else if (event.type === "pointerup" && targetId && id !== targetId) {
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
    cancelAnimationFrame(this.edgeFrame);
    this.edgeFrame = 0;
    this.edgeTime = 0;
    this.collapse = 0;
    this.dragShifts.clear();
    const source = this.drag?.itemId && this.cards.get(this.drag.itemId);
    if (source && this.dragSlot.parentNode) this.dragSlot.replaceWith(source.frame);
    this.dragSlot.remove();
    this.drag = null;
    this.renderedStart = -1;
    this.removeAttribute("data-dragging");
    this.removeAttribute("data-removing");
    this.removeAttribute("data-card-dragging");
    for (const card of this.cards.values()) {
      card.button.removeAttribute("data-queue-dragging");
      card.frame.removeAttribute("data-removing");
      card.frame.removeAttribute("data-shifted");
      card.frame.removeAttribute("data-shifted-right");
      card.frame.removeAttribute("data-collapsing");
      card.frame.style.removeProperty("transform");
      card.frame.removeAttribute("data-lifted");
      card.frame.style.removeProperty("translate");
      card.frame.style.removeProperty("position");
      card.frame.style.removeProperty("left");
      card.frame.style.removeProperty("width");
    }
    window.removeEventListener("pointermove", this.pointerMove);
    window.removeEventListener("pointerup", this.pointerUp);
    window.removeEventListener("pointercancel", this.pointerUp);
    if (this.isConnected) this.renderWindow();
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
    const dragging = this.drag?.moved && this.drag.itemId ? this.drag : null;
    const source = dragging ? this.allItems.findIndex((item) => item.id === dragging.itemId) : -1;
    const target = dragging ? this.allItems.findIndex((item) => item.id === dragging.targetId) : -1;
    const removing = Boolean(dragging && dragging.pointerY - dragging.y <= -removeThreshold);
    const length = this.allItems.length;
    const edges = queueEdges(length, scroll, width, step, gap);
    const leftReveal = edges && queueEdgeReveal(edges.left, edges.cardWidth, gap);
    const rightReveal = edges && queueEdgeReveal(edges.right, edges.cardWidth, gap);
    const cardWidth = step - gap;
    for (let index = start; index < end; index++) {
      const item = this.allItems[index]!;
      const card = this.cards.get(item.id);
      if (!card) continue;
      const shiftLeft =
        source >= 0 && (removing ? index > source : index > source && index <= target);
      const shiftRight = source >= 0 && !removing && index < source && index >= target;
      card.frame.toggleAttribute("data-shifted", shiftLeft);
      card.frame.toggleAttribute("data-shifted-right", shiftRight);
      const collapsing = source >= 0;
      const shift = collapsing ? (this.dragShifts.get(item.id) ?? 0) : 0;
      card.frame.toggleAttribute("data-collapsing", collapsing);
      if (collapsing) card.frame.style.transform = `translateX(${shift * step}px)`;
      else card.frame.style.removeProperty("transform");
      const slot = index + shift;
      const left = slot * step - scroll;
      const fullyVisible = !edges || (slot >= edges.first && slot <= edges.last);
      let offset = 0;
      let paintedWidth = cardWidth;
      let visible = fullyVisible;
      if (edges && leftReveal && rightReveal) {
        if (Math.abs(slot - edges.first) < 0.001 && edges.first > 0) {
          const extension = edges.left - leftReveal.width - leftReveal.gap;
          offset = -extension;
          paintedWidth += extension;
        }
        if (Math.abs(slot - edges.last) < 0.001 && edges.last < length - 1) {
          paintedWidth += edges.right - rightReveal.width - rightReveal.gap;
        }
        if (slot === edges.first - 1 && leftReveal.width > 0) {
          offset = -left;
          paintedWidth = leftReveal.width;
          visible = true;
        }
        if (slot === edges.last + 1 && rightReveal.width > 0) {
          offset = width - rightReveal.width - left;
          paintedWidth = rightReveal.width;
          visible = true;
        }
      }
      if (collapsing && shift !== 0 && index !== source) {
        const right = left + cardWidth;
        visible = right > 0 && left < width;
        offset = left < 0 ? -left : 0;
        paintedWidth = Math.max(0, Math.min(width, right) - Math.max(0, left));
      }
      if (this.drag?.moved && item.id === this.drag.itemId) continue;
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
      if (!ids.has(id) && !(this.drag?.moved && id === this.drag.itemId)) {
        card.frame.remove();
        this.cards.delete(id);
      }
    }
    if (this.drag?.itemId && !ids.has(this.drag.itemId)) this.dragSlot.remove();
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
      const slot =
        this.drag?.moved && item.id === this.drag.itemId ? this.dragSlot : existing.frame;
      if (slot === this.dragSlot) {
        slot.className = "queue-strip-drag-slot";
      }
      if (next !== slot) this.insertBefore(slot, next ?? this.trailing);
      next = slot.nextElementSibling;
    }
    this.hidden = items.length === 0;
  }
}

customElements.define("bezdna-queue-strip", BezdnaQueueStrip);
