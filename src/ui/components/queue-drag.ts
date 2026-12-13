import { queueFlingPosition, queueSnapPosition, scrollInterpolation } from "./queue-geometry";

export const QUEUE_REMOVE_THRESHOLD = 48;

export interface QueueDragCard {
  index: number;
  frame: HTMLElement;
}

export interface QueueDragHost {
  readonly element: HTMLElement;
  readonly prefersReducedMotion: boolean;
  getGeometry(): { width: number; padding: number; gap: number; step: number; cardHeight: number };
  getItemCount(): number;
  getItemIdAt(index: number): string | undefined;
  getItemIndex(id: string): number | undefined;
  getCard(id: string): QueueDragCard | undefined;
  getCards(): IterableIterator<[string, QueueDragCard]>;
  clampScroll(position: number): number;
  nearestSlot(position: number): number;
  cancelScrollForPointer(): void;
  cancelTransitions(): void;
  onPanTo(position: number): void;
  onSettleTo(position: number, extraDuration?: number): void;
  onSyncScroll(position: number): void;
  onResetRendered(): void;
  onRender(): void;
  onAnimateChange(update: () => void): void;
  onRemove(id: string): void;
  onReorder(id: string, targetId: string): void;
}

export class QueueDragController {
  readonly dragSlot = document.createElement("div");
  readonly shifts = new Map<string, number>();
  private state: {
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
    boundsLeft: number;
    lastLeft: number;
    lastWidth: number;
    lastSlotWidth: number;
    lastTranslate: string;
    lastRemoving: boolean | null;
  } | null = null;
  private suppressClick = false;
  private edgeFrame = 0;
  private edgeTime = 0;
  private edgeSnapPending = false;
  private collapse = 0;
  private _dropPending = false;

  private readonly host: QueueDragHost;

  constructor(host: QueueDragHost) {
    this.host = host;
  }

  get active(): boolean {
    return this.state !== null;
  }

  get moved(): boolean {
    return Boolean(this.state?.moved);
  }

  get dropPending(): boolean {
    return this._dropPending;
  }

  get draggedItemId(): string | null {
    return this.state?.itemId ?? null;
  }

  get movedItemId(): string | null {
    return this.state?.moved ? this.state.itemId : null;
  }

  get targetId(): string | null {
    return this.state?.targetId ?? null;
  }

  get isRemoving(): boolean {
    return Boolean(this.state && this.state.pointerY - this.state.y <= -QUEUE_REMOVE_THRESHOLD);
  }

  scaleForStepChange(ratio: number, limit: number): void {
    if (this.state) this.state.scroll = Math.min(this.state.scroll * ratio, limit);
  }

  refreshBounds(): void {
    if (this.state?.moved && this.state.itemId) {
      this.state.boundsLeft = this.host.element.getBoundingClientRect().left;
    }
  }

  handleItemsUpdated(draggedItemExists: boolean): void {
    if (!this.state || this._dropPending) return;
    if (this.state.itemId && !draggedItemExists) {
      const removedFrame = this.host.getCard(this.state.itemId)?.frame;
      this.stopDrag(false, false);
      removedFrame?.remove();
    }
  }

  cancelDragClick = (event: MouseEvent): void => {
    if (!this.suppressClick) return;
    this.suppressClick = false;
    event.preventDefault();
    event.stopImmediatePropagation();
  };

  pointerDown = (event: PointerEvent): void => {
    const { element } = this.host;
    if (this.state || event.pointerType !== "mouse" || (event.button !== 0 && event.button !== 1))
      return;
    if (
      event.button === 0 &&
      (!(event.target instanceof Element) || !event.target.closest(".queue-strip-card"))
    )
      return;
    if (event.button === 1) event.preventDefault();
    this.host.cancelScrollForPointer();
    this.suppressClick = false;
    this.state = {
      id: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      itemId:
        event.button === 0 && event.target instanceof Element
          ? (event.target.closest<HTMLElement>(".queue-strip-card")?.dataset.entryId ?? null)
          : null,
      targetId: null,
      scroll: element.scrollLeft,
      moved: false,
      lastX: event.clientX,
      lastMovement: event.timeStamp,
      velocity: 0,
      pointerX: event.clientX,
      pointerY: event.clientY,
      boundsLeft: 0,
      lastLeft: -1,
      lastWidth: -1,
      lastSlotWidth: -1,
      lastTranslate: "",
      lastRemoving: null,
    };
    window.addEventListener("pointermove", this.pointerMove);
    window.addEventListener("pointerup", this.pointerUp);
    window.addEventListener("pointercancel", this.pointerUp);
  };

  cancelDrag(): void {
    const drag = this.state;
    if (!drag || this._dropPending) return;
    this.suppressClick = drag.itemId !== null;
    if (this.host.element.hasPointerCapture(drag.id)) {
      this.host.element.releasePointerCapture(drag.id);
    }
    this.stopDrag(true, this.edgeSnapPending || (drag.moved && !drag.itemId));
  }

  finishDrop(): void {
    if (!this._dropPending || !this.host.element.isConnected) return;
    this.host.onAnimateChange(() => this.stopDrag());
  }

  stopDrag(render = true, snapScroll = this.edgeSnapPending): void {
    const { element } = this.host;
    const { step } = this.host.getGeometry();
    const snap = snapScroll && element.isConnected && step > 0;
    this.edgeSnapPending = false;
    this._dropPending = false;
    cancelAnimationFrame(this.edgeFrame);
    this.edgeFrame = 0;
    this.edgeTime = 0;
    this.collapse = 0;
    this.shifts.clear();
    const source = this.state?.itemId ? this.host.getCard(this.state.itemId) : undefined;
    if (source && this.dragSlot.parentNode) this.dragSlot.replaceWith(source.frame);
    this.dragSlot.remove();
    this.state = null;
    this.host.onResetRendered();
    element.removeAttribute("data-dragging");
    element.removeAttribute("data-removing");
    element.removeAttribute("data-card-dragging");
    for (const [, card] of this.host.getCards()) {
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
    if (render && element.isConnected) this.host.onRender();
    if (snap) {
      this.host.onSettleTo(this.host.nearestSlot(element.scrollLeft));
    }
  }

  private pointerMove = (event: PointerEvent): void => {
    const drag = this.state;
    if (!drag || drag.id !== event.pointerId || this._dropPending) return;
    const delta = event.clientX - drag.x;
    const vertical = event.clientY - drag.y;
    if (!drag.moved && Math.hypot(delta, vertical) < 5) return;
    if (!drag.moved) {
      this.host.element.setPointerCapture(event.pointerId);
      drag.moved = true;
      if (drag.itemId) {
        drag.boundsLeft = this.host.element.getBoundingClientRect().left;
        this.host.cancelTransitions();
      }
      this.host.element.setAttribute("data-dragging", "");
    }
    if (drag.itemId) {
      drag.pointerX = event.clientX;
      drag.pointerY = event.clientY;
      this.updateCardDrag();
      if (!this.edgeFrame) {
        this.edgeTime = 0;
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
    this.host.onPanTo(drag.scroll - delta);
    event.preventDefault();
  };

  private pointerUp = (event: PointerEvent): void => {
    const drag = this.state;
    if (!drag || event.pointerId !== drag.id || this._dropPending) return;
    const { element } = this.host;
    this.suppressClick = drag.moved && event.button === 0;
    if (drag.moved && drag.itemId) {
      const id = drag.itemId;
      const remove =
        event.type === "pointerup" && event.clientY - drag.y <= -QUEUE_REMOVE_THRESHOLD;
      const targetId = drag.targetId;
      if (element.hasPointerCapture(event.pointerId))
        element.releasePointerCapture(event.pointerId);
      if (remove && this.host.getItemIndex(id) !== undefined) {
        this._dropPending = true;
        this.host.onRemove(id);
      } else if (event.type === "pointerup" && targetId && id !== targetId) {
        this._dropPending = true;
        this.host.onReorder(id, targetId);
      } else {
        this.host.onAnimateChange(() => this.stopDrag());
      }
      return;
    }
    const { width, gap, step } = this.host.getGeometry();
    if (drag.moved && event.type === "pointerup" && step > 0) {
      const scroll = element.scrollLeft;
      const clampedPan = this.host.clampScroll(drag.scroll - (event.clientX - drag.x));
      const direction = Math.sign(clampedPan - drag.scroll);
      const fling = this.host.prefersReducedMotion
        ? null
        : queueFlingPosition(
            clampedPan,
            step,
            drag.velocity,
            Math.max(0, event.timeStamp - drag.lastMovement),
          );
      const target = this.host.clampScroll(
        fling ?? queueSnapPosition(this.host.getItemCount(), scroll, width, step, gap, direction),
      );
      const travel = Math.abs(target - scroll);
      this.host.onSettleTo(target, fling === null ? 0 : Math.min(240, (travel / step) * 70));
    }
    if (element.hasPointerCapture(event.pointerId)) element.releasePointerCapture(event.pointerId);
    this.stopDrag();
  };

  private updateCardDrag(): void {
    const drag = this.state;
    if (!drag?.itemId) return;
    const { element } = this.host;
    const { width, padding, gap, step, cardHeight } = this.host.getGeometry();
    const delta = drag.pointerX - drag.x;
    const vertical = drag.pointerY - drag.y;
    const card = this.host.getCard(drag.itemId);
    if (!card || step <= 0) return;
    const from = this.host.getItemIndex(drag.itemId);
    if (from === undefined) return;
    if (!card.frame.hasAttribute("data-lifted")) {
      this.dragSlot.className = "queue-strip-drag-slot";
      card.frame.before(this.dragSlot);
      element.append(card.frame);
      card.frame.style.removeProperty("visibility");
      card.frame.style.removeProperty("opacity");
      card.frame.style.removeProperty("margin-inline-start");
      card.frame.style.removeProperty("margin-inline-end");
      element.setAttribute("data-card-dragging", "");
      card.frame.setAttribute("data-lifted", "");
    }
    const inset = padding / 2;
    const frameLeft = from * step + inset;
    const frameWidth = step - gap;
    if (drag.lastLeft !== frameLeft) {
      drag.lastLeft = frameLeft;
      card.frame.style.left = `${frameLeft}px`;
    }
    if (drag.lastWidth !== frameWidth) {
      drag.lastWidth = frameWidth;
      card.frame.style.width = `${frameWidth}px`;
    }
    const slotWidth = frameWidth * (1 - this.collapse);
    if (drag.lastSlotWidth !== slotWidth) {
      drag.lastSlotWidth = slotWidth;
      this.dragSlot.style.flexBasis = `${slotWidth}px`;
      this.dragSlot.style.marginInlineEnd = `${frameWidth - slotWidth}px`;
    }
    const removing = vertical <= -QUEUE_REMOVE_THRESHOLD;
    const scroll = element.scrollLeft;
    const origin = from * step - scroll;
    const position = Math.max(0, Math.min(width - frameWidth, from * step + delta - drag.scroll));
    const target = Math.min(this.host.getItemCount() - 1, Math.round((position + scroll) / step));
    const nextTargetId = this.host.getItemIdAt(target) ?? drag.itemId;
    const targetChanged = drag.targetId !== nextTargetId;
    drag.targetId = nextTargetId;
    if (drag.lastRemoving !== removing) {
      drag.lastRemoving = removing;
      element.toggleAttribute("data-removing", removing);
      card.frame.toggleAttribute("data-removing", removing);
    }
    const maxLift = cardHeight + gap;
    const lift = Math.min(0, Math.max(-maxLift, vertical * 0.7));
    const translate = `${position - origin}px ${lift}px`;
    if (drag.lastTranslate !== translate || targetChanged) {
      drag.lastTranslate = translate;
      card.frame.style.translate = translate;
      this.host.onRender();
    }
  }

  private scrollDragEdge = (now: number): void => {
    this.edgeFrame = 0;
    const drag = this.state;
    if (!drag?.moved || !drag.itemId || this._dropPending) return;
    const { element } = this.host;
    const { width, padding, step } = this.host.getGeometry();
    const inset = padding / 2;
    const left = drag.boundsLeft + inset;
    const right = left + width;
    const zone = step / 2;
    const edge =
      drag.pointerX < left + zone
        ? -Math.min(1, (left + zone - drag.pointerX) / zone)
        : Math.max(0, Math.min(1, (drag.pointerX - right + zone) / zone));
    const elapsed = this.edgeTime ? Math.min(32, now - this.edgeTime) : 1000 / 60;
    this.edgeTime = now;
    const goal = drag.pointerY - drag.y <= -QUEUE_REMOVE_THRESHOLD ? 1 : 0;
    const previousCollapse = this.collapse;
    this.collapse += (goal - this.collapse) * scrollInterpolation(elapsed);
    if (Math.abs(goal - this.collapse) < 0.001) this.collapse = goal;
    let settled = this.collapse === goal;
    let changed = this.collapse !== previousCollapse;
    const source = this.host.getItemIndex(drag.itemId);
    if (source === undefined) return;
    const target =
      drag.targetId === null ? source : (this.host.getItemIndex(drag.targetId) ?? source);
    for (const [id, card] of this.host.getCards()) {
      const index = card.index;
      const reorder =
        index > source && index <= target ? -1 : index < source && index >= target ? 1 : 0;
      const removed = index > source ? -1 : 0;
      const desired = reorder * (1 - this.collapse) + removed * this.collapse;
      const current = this.shifts.get(id) ?? 0;
      const rawNext = current + (desired - current) * scrollInterpolation(elapsed);
      const next = Math.abs(rawNext - desired) < 0.001 ? desired : rawNext;
      if (next !== current) {
        this.shifts.set(id, next);
        changed = true;
      }
      if (next !== desired) settled = false;
    }
    if (!goal && edge) {
      const previous = element.scrollLeft;
      element.scrollLeft = this.host.clampScroll(previous + (edge * step * elapsed) / 120);
      if (element.scrollLeft !== previous) {
        this.edgeSnapPending = true;
        changed = true;
        settled = false;
      }
      this.host.onSyncScroll(element.scrollLeft);
    } else if (this.edgeSnapPending && step > 0) {
      const current = element.scrollLeft;
      const snap = this.host.nearestSlot(current);
      const distance = snap - current;
      if (Math.abs(distance) <= 2 || this.host.prefersReducedMotion) {
        element.scrollLeft = snap;
        this.edgeSnapPending = false;
      } else {
        element.scrollLeft = current + distance * scrollInterpolation(elapsed);
        if (element.scrollLeft === current) {
          element.scrollLeft = snap;
          this.edgeSnapPending = false;
        } else {
          settled = false;
        }
      }
      if (element.scrollLeft !== current) changed = true;
      this.host.onSyncScroll(element.scrollLeft);
    }
    if (changed) {
      this.updateCardDrag();
      this.host.onRender();
    }
    if (!settled) this.edgeFrame = requestAnimationFrame(this.scrollDragEdge);
  };
}
