import { cssTimeToMilliseconds } from "../primitives/css-time";
import { dominantWheelDelta } from "../primitives/wheel";
import { scrollInterpolation } from "./queue-geometry";

export interface QueueScrollHost {
  readonly element: HTMLElement;
  readonly isDraggingCard: boolean;
  readonly prefersReducedMotion: boolean;
  getGeometry(): { width: number; gap: number; step: number };
  getItemCount(): number;
  getEdgeCards(direction: -1 | 1, count: number): HTMLElement[];
  onRender(): void;
  onDestinationChange(): void;
}

export class QueueScrollController {
  private targetScroll = 0;
  private frame = 0;
  private wheelIdle = 0;
  private wheelPull = 0;
  private pulledCards: HTMLElement[] = [];
  private wheelMotion: { position: number; velocity: number } | null = null;
  private lastFrame = 0;
  private settling: { from: number; start: number | null; duration: number } | null = null;

  private readonly host: QueueScrollHost;

  constructor(host: QueueScrollHost) {
    this.host = host;
  }

  get destination(): number {
    const { step } = this.host.getGeometry();
    if (this.wheelIdle && step > 0) return this.nearestSlot(this.targetScroll);
    return this.frame ? this.targetScroll : this.host.element.scrollLeft;
  }

  get isAnimating(): boolean {
    return this.frame !== 0;
  }

  clamp(position: number): number {
    const { element } = this.host;
    return Math.max(0, Math.min(element.scrollWidth - element.clientWidth, position));
  }

  nearestSlot(position: number): number {
    const { step } = this.host.getGeometry();
    if (step <= 0) return this.clamp(position);
    return this.clamp(Math.round(position / step) * step);
  }

  scaleForStepChange(ratio: number, limit: number): void {
    this.targetScroll = Math.min(this.targetScroll * ratio, limit);
    if (this.settling) this.settling.from = Math.min(this.settling.from * ratio, limit);
    if (this.wheelMotion) {
      this.wheelMotion.position = Math.min(this.wheelMotion.position * ratio, limit);
      this.wheelMotion.velocity *= ratio;
    }
  }

  syncDirectScroll(position: number): void {
    this.targetScroll = position;
  }

  handleWheel = (event: WheelEvent): void => {
    const { element } = this.host;
    const { width, step } = this.host.getGeometry();
    const delta = dominantWheelDelta(event);
    if (!delta || !this.host.getItemCount()) return;
    if (element.scrollWidth <= element.clientWidth && this.host.prefersReducedMotion) return;
    event.preventDefault();
    if (this.host.isDraggingCard) return;
    if (!element.hasAttribute("data-wheel-scrolling")) {
      this.wheelMotion = { position: element.scrollLeft, velocity: 0 };
      this.lastFrame = 0;
    }
    element.setAttribute("data-wheel-scrolling", "");
    const continuing = this.wheelIdle !== 0;
    const current = continuing ? this.targetScroll : element.scrollLeft;
    const unit =
      event.deltaMode === WheelEvent.DOM_DELTA_LINE
        ? step / 3
        : event.deltaMode === WheelEvent.DOM_DELTA_PAGE
          ? width
          : 1;
    this.settling = null;
    const requested = current + delta * unit;
    this.targetScroll = this.clamp(requested);
    const overflow = requested - this.targetScroll;
    this.wheelPull = overflow
      ? overflow + (Math.sign(overflow) === Math.sign(this.wheelPull) ? this.wheelPull : 0)
      : 0;
    this.wheelPull = Math.max(-step, Math.min(step, this.wheelPull));
    this.paintEdgePull(this.wheelPull);
    if (!this.frame) this.frame = requestAnimationFrame(this.animate);
    window.clearTimeout(this.wheelIdle);
    this.wheelIdle = window.setTimeout(() => {
      this.wheelIdle = 0;
      this.releaseEdgePull();
      if (this.host.getGeometry().step <= 0) {
        element.removeAttribute("data-wheel-scrolling");
        return;
      }
      this.targetScroll = this.nearestSlot(this.targetScroll);
      if (!this.frame) this.frame = requestAnimationFrame(this.animate);
      this.host.onDestinationChange();
    }, 80);
    this.host.onDestinationChange();
  };

  scrollCards(direction: number): void {
    const { step } = this.host.getGeometry();
    if (step <= 0) return;
    this.clearWheelState();
    const current = this.frame ? this.targetScroll : this.host.element.scrollLeft;
    this.settling = null;
    this.targetScroll = this.clamp((Math.round(current / step) + direction) * step);
    this.settle();
  }

  scrollToBoundary(direction: -1 | 1): void {
    this.clearWheelState();
    this.targetScroll = direction < 0 ? 0 : this.clamp(this.host.element.scrollWidth);
    this.settle();
  }

  scrollToTrack(index: number): void {
    const { gap, step, width } = this.host.getGeometry();
    if (index < 0 || index >= this.host.getItemCount() || step <= 0) return;
    this.clearWheelState();
    const center = index * step + (step - gap) / 2;
    const nearestSlot = Math.round((center - width / 2) / step);
    this.targetScroll = this.clamp(nearestSlot * step);
    this.settle();
  }

  scrollActiveIntoView(activeIndex: number, itemCount: number): void {
    const { width, gap, step } = this.host.getGeometry();
    if (activeIndex < 0 || width <= 0 || !this.host.element.clientWidth) return;
    const scroll = this.host.element.scrollLeft;
    const previous = Math.max(0, activeIndex - 1);
    const next = Math.min(itemCount - 1, activeIndex + 1);
    const left = previous * step;
    const right = (next + 1) * step - gap;
    const target = left < scroll - 1 ? left : right > scroll + width + 1 ? right - width : scroll;
    if (target !== scroll) {
      this.targetScroll = target;
      this.settle();
    }
  }

  panTo(position: number): void {
    this.targetScroll = this.clamp(position);
    this.paintEdgePull(position - this.targetScroll);
    if (!this.frame) this.frame = requestAnimationFrame(this.animate);
  }

  releaseEdgePull(): void {
    this.wheelPull = 0;
    this.paintEdgePull(0);
  }

  private paintEdgePull(overflow: number): void {
    const { gap, step, width } = this.host.getGeometry();
    const direction = overflow < 0 ? -1 : 1;
    const count = Math.min(this.host.getItemCount(), Math.round((width + gap) / step));
    const cards =
      overflow && gap > 0 && step > gap && count > 1 && !this.host.prefersReducedMotion
        ? this.host.getEdgeCards(direction, count)
        : [];
    const active = cards.length === count && count > 1 ? cards : [];
    for (const card of this.pulledCards) {
      if (active.includes(card)) continue;
      card.removeAttribute("data-edge-pulling");
      card.style.removeProperty("scale");
      card.style.removeProperty("translate");
    }
    this.pulledCards = active;
    if (!active.length) return;
    const pressure = Math.abs(overflow);
    const stretch = (gap * pressure) / (pressure + 2 * gap);
    const ratio = stretch / (step - gap);
    for (const [index, card] of active.entries()) {
      const first = index === 0;
      const last = index === active.length - 1;
      card.setAttribute("data-edge-pulling", "");
      card.style.transformOrigin = first === direction < 0 ? "left center" : "right center";
      card.style.scale = `${first ? 1 + ratio : last ? 1 - ratio : 1} 1`;
      card.style.translate = first || last ? "none" : `${-direction * stretch}px`;
    }
  }

  settleTo(position: number, extraDuration = 0): void {
    this.targetScroll = this.clamp(position);
    this.settle(extraDuration);
  }

  settle(extraDuration = 0): void {
    const timing = getComputedStyle(this.host.element).getPropertyValue("--motion-interaction");
    const duration = cssTimeToMilliseconds(timing);
    this.settling =
      !this.host.prefersReducedMotion && duration > 0
        ? { from: this.host.element.scrollLeft, start: null, duration: duration + extraDuration }
        : null;
    this.lastFrame = 0;
    if (!this.frame) this.frame = requestAnimationFrame(this.animate);
    this.host.onDestinationChange();
  }

  cancelForPointer(): void {
    this.clearWheelState();
    cancelAnimationFrame(this.frame);
    this.frame = 0;
    this.lastFrame = 0;
    this.settling = null;
  }

  dispose(): void {
    this.clearWheelState();
    cancelAnimationFrame(this.frame);
    this.frame = 0;
    this.lastFrame = 0;
    this.settling = null;
  }

  private clearWheelState(): void {
    window.clearTimeout(this.wheelIdle);
    this.wheelIdle = 0;
    this.releaseEdgePull();
    this.host.element.removeAttribute("data-wheel-scrolling");
  }

  private animate = (now: number): void => {
    const { element } = this.host;
    this.targetScroll = this.clamp(this.targetScroll);
    const settling = this.settling;
    if (settling) {
      settling.start ??= now;
      const progress = Math.min(1, (now - settling.start) / settling.duration);
      const eased = 1 - (1 - progress) ** 2;
      element.scrollLeft = settling.from + (this.targetScroll - settling.from) * eased;
      this.host.onRender();
      if (progress < 1) {
        this.frame = requestAnimationFrame(this.animate);
      } else {
        this.settling = null;
        this.frame = 0;
        if (!this.wheelIdle) element.removeAttribute("data-wheel-scrolling");
      }
      return;
    }
    const elapsed = this.lastFrame ? Math.min(now - this.lastFrame, 32) : 1000 / 60;
    this.lastFrame = now;
    const wheel = element.hasAttribute("data-wheel-scrolling") ? this.wheelMotion : null;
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
      element.scrollLeft = settled ? this.targetScroll : wheel.position;
      this.host.onRender();
      if (!settled) {
        this.frame = requestAnimationFrame(this.animate);
      } else {
        this.frame = 0;
        this.lastFrame = 0;
        if (!this.wheelIdle) element.removeAttribute("data-wheel-scrolling");
      }
      return;
    }
    const distance = this.targetScroll - element.scrollLeft;
    const previous = element.scrollLeft;
    element.scrollLeft +=
      Math.abs(distance) < 0.5 ? distance : distance * scrollInterpolation(elapsed);
    this.host.onRender();
    this.frame =
      Math.abs(distance) < 0.5 || element.scrollLeft === previous
        ? 0
        : requestAnimationFrame(this.animate);
    if (!this.frame) this.lastFrame = 0;
  };
}
