import "./queue-strip.css";
import { BezdnaButton } from "../primitives/button";
import { cssTimeToMilliseconds } from "../primitives/css-time";
import { BezdnaText } from "../primitives/text";
import { dominantWheelDelta } from "../primitives/wheel";
import { getCoverAccentHex } from "../../core/averagecolor";
import {
  queueCardEdges,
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
  private itemsById = new Map<string, { item: QueueStripItem; index: number }>();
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
  private edgeSnapPending = false;
  private collapse = 0;
  private dropPending = false;
  private readonly cardAnimations = new Map<HTMLElement, Animation>();
  private readonly dragShifts = new Map<string, number>();
  private renderedStart = -1;
  private renderedEnd = -1;
  private width = 0;
  private padding = 0;
  private gap = 0;
  private step = 0;
  private cardHeight = 0;
  private lastFrame = 0;
  private renderedScroll = -1;
  private settling: { from: number; start: number | null; duration: number } | null = null;

  private measure = (): void => {
    const style = getComputedStyle(this);
    this.padding = parseFloat(style.paddingLeft) + parseFloat(style.paddingRight);
    const previousStep = this.step;
    const previousScroll = this.renderedScroll < 0 ? this.scrollLeft : this.renderedScroll;
    this.width = Math.max(0, this.clientWidth - this.padding);
    this.gap = parseFloat(style.columnGap) || 0;
    const preferredWidth = parseFloat(style.getPropertyValue("--size-queue-card-width"));
    const { visibleCards, step } = queueGeometry(this.width, this.gap, preferredWidth);
    this.step = step;
    this.cardHeight = parseFloat(style.getPropertyValue("--size-queue-card-height")) || 0;
    this.renderedScroll = -1;
    if (this.width > 0 && previousStep > this.gap && step !== previousStep) {
      // Preserve the card and fractional offset at the left edge across slot size changes.
      const ratio = step / previousStep;
      const limit = Math.max(0, (this.allItems.length - visibleCards) * step);
      const alignedScroll = Math.round(previousScroll / previousStep) * previousStep;
      const anchor = Math.abs(alignedScroll - previousScroll) <= 1 ? alignedScroll : previousScroll;
      const scroll = Math.min(anchor * ratio, limit);
      this.targetScroll = Math.min(this.targetScroll * ratio, limit);
      if (this.settling) this.settling.from = Math.min(this.settling.from * ratio, limit);
      if (this.wheelMotion) {
        this.wheelMotion.position = Math.min(this.wheelMotion.position * ratio, limit);
        this.wheelMotion.velocity *= ratio;
      }
      if (this.drag) this.drag.scroll = Math.min(this.drag.scroll * ratio, limit);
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
    if (this.wheelIdle && this.step > 0) return this.nearestScrollSlot(this.targetScroll);
    return this.frame ? this.targetScroll : this.scrollLeft;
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
    for (const animation of this.cardAnimations.values()) animation.cancel();
    this.cardAnimations.clear();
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
      this.targetScroll = this.nearestScrollSlot(this.targetScroll);
      if (!this.frame) this.frame = requestAnimationFrame(this.animateScroll);
      this.notifyScrollDestination();
    }, 80);
    this.notifyScrollDestination();
  };

  private clampScroll(position: number): number {
    return Math.max(0, Math.min(this.scrollWidth - this.clientWidth, position));
  }

  private nearestScrollSlot(position: number): number {
    return this.clampScroll(Math.round(position / this.step) * this.step);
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
    if (this.drag || event.pointerType !== "mouse" || (event.button !== 0 && event.button !== 1))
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
    if (!drag || drag.id !== event.pointerId || this.dropPending) return;
    const delta = event.clientX - drag.x;
    const vertical = event.clientY - drag.y;
    if (!drag.moved && Math.hypot(delta, vertical) < 5) return;
    if (!drag.moved) {
      this.setPointerCapture(event.pointerId);
      drag.moved = true;
      if (drag.itemId) {
        for (const animation of this.cardAnimations.values()) animation.cancel();
        this.cardAnimations.clear();
      }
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
    const from = this.itemsById.get(drag.itemId)?.index;
    if (from === undefined) return;
    if (!card.frame.hasAttribute("data-lifted")) {
      this.dragSlot.className = "queue-strip-drag-slot";
      card.frame.before(this.dragSlot);
      this.append(card.frame);
    }
    const inset = this.padding / 2;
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
    const scroll = this.scrollLeft;
    const origin = from * this.step - scroll;
    const position = Math.max(
      0,
      Math.min(this.width - this.step + this.gap, from * this.step + delta - drag.scroll),
    );
    const target = Math.min(this.allItems.length - 1, Math.round((position + scroll) / this.step));
    drag.targetId = this.allItems[target]?.id ?? drag.itemId;
    this.toggleAttribute("data-removing", removing);
    this.setAttribute("data-card-dragging", "");
    card.frame.toggleAttribute("data-removing", removing);
    card.frame.setAttribute("data-lifted", "");
    const maxLift = this.cardHeight + this.gap;
    const lift = Math.min(0, Math.max(-maxLift, vertical * 0.7));
    card.frame.style.translate = `${position - origin}px ${lift}px`;
    this.renderedScroll = -1;
    this.renderWindow();
  }

  private scrollDragEdge = (now: number): void => {
    this.edgeFrame = 0;
    const drag = this.drag;
    if (!drag?.moved || !drag.itemId || this.dropPending) return;
    const rect = this.getBoundingClientRect();
    const inset = this.padding / 2;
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
    const source = this.itemsById.get(drag.itemId)?.index;
    if (source === undefined) return;
    const target =
      drag.targetId === null ? source : (this.itemsById.get(drag.targetId)?.index ?? source);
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
    if (!goal && edge) {
      const previous = this.scrollLeft;
      this.scrollLeft = this.clampScroll(previous + (edge * this.step * elapsed) / 120);
      this.edgeSnapPending ||= this.scrollLeft !== previous;
      this.targetScroll = this.scrollLeft;
    } else if (this.edgeSnapPending && this.step > 0) {
      const current = this.scrollLeft;
      const snap = this.nearestScrollSlot(current);
      const distance = snap - current;
      if (Math.abs(distance) <= 2 || this.prefersReducedMotion()) {
        this.scrollLeft = snap;
        this.edgeSnapPending = false;
      } else {
        this.scrollLeft = current + distance * scrollInterpolation(elapsed);
        if (this.scrollLeft === current) {
          this.scrollLeft = snap;
          this.edgeSnapPending = false;
        }
      }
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
    if (!this.drag || event.pointerId !== this.drag.id || this.dropPending) return;
    this.suppressClick = this.drag.moved && event.button === 0;
    if (this.drag.moved && this.drag.itemId) {
      const id = this.drag.itemId;
      const remove = event.type === "pointerup" && event.clientY - this.drag.y <= -removeThreshold;
      const targetId = this.drag.targetId;
      if (this.hasPointerCapture(event.pointerId)) this.releasePointerCapture(event.pointerId);
      if (remove && this.itemsById.has(id)) {
        this.dropPending = true;
        this.dispatchEvent(new CustomEvent("queue-remove", { detail: id, bubbles: true }));
      } else if (event.type === "pointerup" && targetId && id !== targetId) {
        this.dropPending = true;
        this.dispatchEvent(
          new CustomEvent("queue-reorder", { detail: { id, targetId }, bubbles: true }),
        );
      } else {
        this.animateQueueChange(() => this.stopDrag());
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
    const timing = getComputedStyle(this).getPropertyValue("--motion-interaction");
    const duration = cssTimeToMilliseconds(timing);
    this.settling =
      !this.prefersReducedMotion() && duration > 0
        ? { from: this.scrollLeft, start: null, duration: duration + extraDuration }
        : null;
    this.lastFrame = 0;
    if (!this.frame) this.frame = requestAnimationFrame(this.animateScroll);
    this.notifyScrollDestination();
  }

  cancelDrag(): void {
    const drag = this.drag;
    if (!drag || this.dropPending) return;
    this.suppressClick = drag.itemId !== null;
    if (this.hasPointerCapture(drag.id)) this.releasePointerCapture(drag.id);
    this.stopDrag(true, this.edgeSnapPending || (drag.moved && !drag.itemId));
  }

  finishDrop(): void {
    if (!this.dropPending || !this.isConnected) return;
    this.animateQueueChange(() => this.stopDrag());
  }

  private stopDrag(render = true, snapScroll = this.edgeSnapPending): void {
    const snap = snapScroll && this.isConnected && this.step > 0;
    this.edgeSnapPending = false;
    this.dropPending = false;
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
      card.frame.removeAttribute("data-collapsing");
      card.frame.style.removeProperty("transform");
      card.frame.removeAttribute("data-lifted");
      card.frame.style.removeProperty("translate");
      card.frame.style.removeProperty("left");
      card.frame.style.removeProperty("width");
    }
    window.removeEventListener("pointermove", this.pointerMove);
    window.removeEventListener("pointerup", this.pointerUp);
    window.removeEventListener("pointercancel", this.pointerUp);
    if (render && this.isConnected) this.renderWindow();
    if (snap) {
      this.targetScroll = this.nearestScrollSlot(this.scrollLeft);
      this.settleScroll();
    }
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
    const sourceId = this.drag?.moved ? this.drag.itemId : null;
    const cardWidth = step - gap;
    const visibleSlots: { id: string | null; shift: number; left: number }[] = [];
    for (let index = start; index < end; index++) {
      const item = this.allItems[index]!;
      if (!this.cards.has(item.id) || item.id === sourceId) continue;
      const shift = sourceId ? (this.dragShifts.get(item.id) ?? 0) * step : 0;
      visibleSlots.push({ id: item.id, shift, left: index * step + shift - scroll });
    }
    const drag = this.drag;
    if (sourceId && drag) {
      // The drop slot participates in edge sizing without drawing a second card.
      if (drag.pointerY - drag.y > -removeThreshold) {
        const target =
          drag.targetId === null ? undefined : this.itemsById.get(drag.targetId)?.index;
        if (target !== undefined && target >= start && target < end) {
          visibleSlots.push({ id: null, shift: 0, left: target * step - scroll });
        }
      }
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

  private animateQueueChange(update: (rebuild?: boolean) => void, rebuild = false): void {
    if (!this.isConnected || this.hidden || this.prefersReducedMotion()) {
      update();
      return;
    }
    const before = new Map(
      [...this.cards].flatMap(([id, { frame }]) =>
        frame.style.visibility === "hidden"
          ? []
          : [[id, { frame, rect: frame.getBoundingClientRect() }] as const],
      ),
    );
    for (const animation of this.cardAnimations.values()) animation.cancel();
    this.cardAnimations.clear();
    update(rebuild);

    const style = getComputedStyle(this);
    const milliseconds = cssTimeToMilliseconds(style.getPropertyValue("--motion-focus"));
    const easing = style
      .getPropertyValue(rebuild ? "--motion-ease-in-out" : "--motion-ease-out")
      .trim();
    if (!(milliseconds > 0)) return;

    const viewport = rebuild ? this.getBoundingClientRect() : null;
    const waveHeight = parseFloat(style.getPropertyValue("--primitive-space-1")) || 0;
    const sweep = (rect: DOMRect, outgoing: boolean): Keyframe[] => {
      const start = viewport ? viewport.left + (viewport.width - this.width) / 2 : 0;
      const left = rect.left - start;
      const width = Math.max(1, rect.width);
      const clamp = (value: number): number => Math.max(0, Math.min(1, value));
      const offsets = new Set([0, clamp(left / this.width), clamp((left + width) / this.width), 1]);
      return [...offsets].map((offset) => {
        const progress = clamp((offset * this.width - left) / width);
        const covered = progress * 100;
        const y = waveHeight * (outgoing ? -progress : 1 - progress);
        return {
          offset,
          clipPath: outgoing ? `inset(0 0 0 ${covered}%)` : `inset(0 ${100 - covered}% 0 0)`,
          translate: `0 ${y}px`,
        };
      });
    };

    const play = (frame: HTMLElement, frames: Keyframe[], departing = false): void => {
      const animation = frame.animate(frames, { duration: milliseconds, easing });
      frame.toggleAttribute("data-fading-out", departing || frames[1]?.opacity === 0);
      this.cardAnimations.set(frame, animation);
      const cleanup = (): void => {
        const current = this.cardAnimations.get(frame);
        if (current === animation) this.cardAnimations.delete(frame);
        if (!current || current === animation) frame.removeAttribute("data-fading-out");
        if (departing) frame.remove();
      };
      void animation.finished.then(cleanup, cleanup);
    };

    for (const [id, { frame }] of this.cards) {
      const snapshot = before.get(id);
      const previous = snapshot?.rect;
      if (rebuild && snapshot?.frame !== frame) {
        if (frame.style.visibility !== "hidden") {
          play(frame, sweep(frame.getBoundingClientRect(), false));
        }
        continue;
      }
      if (frame.style.visibility === "hidden") {
        if (previous) {
          const next = frame.getBoundingClientRect();
          const translate = `${previous.left - next.left}px ${previous.top - next.top}px`;
          play(frame, [
            { translate, visibility: "visible", opacity: 1 },
            { translate, visibility: "visible", opacity: 0 },
          ]);
        }
        continue;
      }
      if (!previous) {
        play(frame, [{ opacity: 0 }, { opacity: Number(frame.style.opacity || 1) }]);
        continue;
      }
      const next = frame.getBoundingClientRect();
      const x = previous.left - next.left;
      const y = previous.top - next.top;
      if (Math.abs(x) >= 0.5 || Math.abs(y) >= 0.5) {
        play(frame, [{ translate: `${x}px ${y}px` }, { translate: "none" }]);
      }
    }

    // Shuffle can move a visible card outside the whole mounted range.
    const departing = [...before].filter(([id, { frame }]) => this.cards.get(id)?.frame !== frame);
    for (const [, { frame }] of departing) {
      frame.removeAttribute("style");
      frame.setAttribute("data-departing", "");
      frame.inert = true;
      this.append(frame);
    }
    const bounds = departing.length ? this.getBoundingClientRect() : null;
    if (bounds) {
      const scroll = this.scrollLeft;
      for (const [, { frame, rect }] of departing) {
        frame.style.left = `${rect.left - bounds.left + scroll}px`;
        frame.style.top = `${rect.top - bounds.top}px`;
        frame.style.width = `${rect.width}px`;
        play(
          frame,
          rebuild
            ? sweep(rect, true)
            : [
                { opacity: 1, scale: "1" },
                { opacity: 0, scale: "0.9" },
              ],
          true,
        );
      }
    }
  }

  set items(items: QueueStripItem[]) {
    this.setItems(items);
  }

  setItems(items: QueueStripItem[], shuffle = false): void {
    const changed =
      items.length !== this.allItems.length ||
      items.some((item, index) => item.id !== this.allItems[index]?.id);
    const update = (rebuild = false): void => {
      if (changed && this.dropPending) this.stopDrag(false);
      this.updateItems(items, rebuild);
    };
    if (changed && (!this.drag || this.dropPending)) this.animateQueueChange(update, shuffle);
    else update();
  }

  private updateItems(items: QueueStripItem[], rebuild: boolean): void {
    const active = items.findIndex((item) => item.active);
    const activeId = items[active]?.id;
    this.allItems = items;
    this.itemsById = new Map(items.map((item, index) => [item.id, { item, index }]));
    this.renderedStart = -1;
    this.hidden = items.length === 0;
    if (items.length === 0) {
      this.renderCards([]);
      this.activeId = undefined;
      this.dispatchEvent(new CustomEvent("queue-visible", { detail: [] }));
      return;
    }
    if (activeId && activeId !== this.activeId && this.width > 0 && this.clientWidth) {
      const { width, gap, step } = this.geometry;
      const scroll = this.scrollLeft;
      const previous = Math.max(0, active - 1);
      const next = Math.min(items.length - 1, active + 1);
      const left = previous * step;
      const right = (next + 1) * step - gap;
      const target = left < scroll - 1 ? left : right > scroll + width + 1 ? right - width : scroll;
      if (target !== scroll) {
        this.targetScroll = target;
        this.settleScroll();
      }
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
      this.applyCardAccent(card);
    }
  }

  private applyCardAccent(card: { frame: HTMLElement; title: HTMLElement }, accent = ""): void {
    card.frame.style.setProperty("--color-cover-accent", accent);
    card.title.style.color = accent;
  }

  private renderCards(items: QueueStripItem[], start = 0, rebuild = false): void {
    const ids = new Set(items.map((item) => item.id));
    for (const [id, card] of this.cards) {
      const replacedByShuffle = rebuild && items[card.index - start]?.id !== id;
      if ((replacedByShuffle || !ids.has(id)) && !(this.drag?.moved && id === this.drag.itemId)) {
        card.frame.remove();
        this.cards.delete(id);
        this.dragShifts.delete(id);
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
          const current = this.itemsById.get(item.id)?.item;
          const key = current?.imageKey;
          const url = current?.image;
          if (!key || !url || image.getAttribute("src") !== url) return;
          const cached = this.artworkAccents.get(key);
          if (cached) {
            this.applyCardAccent({ frame: card, title }, cached);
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
              if (currentCard) this.applyCardAccent(currentCard, accent);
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
      const accent = item.imageKey ? this.artworkAccents.get(item.imageKey) : undefined;
      this.applyCardAccent(existing, accent);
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
