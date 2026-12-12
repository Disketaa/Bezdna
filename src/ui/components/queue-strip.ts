import "./queue-strip.css";
import { BezdnaButton } from "../primitives/button";
import { BezdnaText } from "../primitives/text";
import { wheelDirection } from "../primitives/wheel";
import { getCoverAccentHex } from "../../core/averagecolor";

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
  private readonly artworkAccents = new Map<string, string>();
  private activeId: string | undefined;
  private resizeObserver: ResizeObserver | null = null;
  private drag: {
    id: number;
    x: number;
    scroll: number;
    moved: boolean;
    lastX: number;
    lastTime: number;
    velocity: number;
  } | null = null;
  private readonly leading = document.createElement("div");
  private readonly trailing = document.createElement("div");
  private suppressClick = false;
  private targetScroll = 0;
  private frame = 0;
  private renderedStart = -1;
  private renderedEnd = -1;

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
    this.resizeObserver = new ResizeObserver(this.renderWindow);
    this.resizeObserver.observe(this);
    this.renderWindow();
  }

  disconnectedCallback(): void {
    this.resizeObserver?.disconnect();
    this.removeEventListener("scroll", this.renderWindow);
    this.removeEventListener("wheel", this.handleWheel);
    this.removeEventListener("pointerdown", this.pointerDown);
    this.removeEventListener("click", this.cancelDragClick, true);
    this.removeEventListener("dragstart", this.preventNativeDrag);
    this.stopDrag();
    this.artworkAccents.clear();
    cancelAnimationFrame(this.frame);
    this.frame = 0;
    this.renderedStart = -1;
  }

  private preventNativeDrag = (event: Event): void => event.preventDefault();
  handleWheel = (event: WheelEvent): void => {
    const direction = wheelDirection(event);
    if (!direction || this.scrollWidth <= this.clientWidth) return;
    event.preventDefault();
    this.scrollCards(direction);
  };
  scrollCards(direction: number): void {
    const gap = parseFloat(getComputedStyle(this).columnGap) || 0;
    const step = (this.getBoundingClientRect().width - 5 * gap) / 6 + gap;
    const current = this.frame ? this.targetScroll : this.scrollLeft;
    this.targetScroll = Math.max(
      0,
      Math.min(
        this.scrollWidth - this.clientWidth,
        (Math.round(current / step) + direction) * step,
      ),
    );
    if (!this.frame) this.frame = requestAnimationFrame(this.animateScroll);
  }

  scrollToTrack(index: number): void {
    if (index < 0 || index >= this.allItems.length) return;
    const gap = parseFloat(getComputedStyle(this).columnGap) || 0;
    const width = this.getBoundingClientRect().width;
    const step = (width - 5 * gap) / 6 + gap;
    const center = index * step + (step - gap) / 2;
    this.targetScroll = Math.max(
      0,
      Math.min(this.scrollWidth - this.clientWidth, center - width / 2),
    );
    if (!this.frame) this.frame = requestAnimationFrame(this.animateScroll);
  }
  private cancelDragClick = (event: MouseEvent): void => {
    if (!this.suppressClick) return;
    this.suppressClick = false;
    event.preventDefault();
    event.stopImmediatePropagation();
  };
  private pointerDown = (event: PointerEvent): void => {
    if (event.pointerType !== "mouse" || (event.button !== 0 && event.button !== 1)) return;
    if (event.button === 1) event.preventDefault();
    this.suppressClick = false;
    cancelAnimationFrame(this.frame);
    this.frame = 0;
    this.drag = {
      id: event.pointerId,
      x: event.clientX,
      scroll: this.scrollLeft,
      moved: false,
      lastX: event.clientX,
      lastTime: event.timeStamp,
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
    if (!drag.moved && Math.abs(delta) < 5) return;
    if (!drag.moved) this.setPointerCapture(event.pointerId);
    drag.moved = true;
    const elapsed = event.timeStamp - drag.lastTime;
    if (elapsed > 0) drag.velocity = (drag.lastX - event.clientX) / elapsed;
    drag.lastX = event.clientX;
    drag.lastTime = event.timeStamp;
    this.setAttribute("data-dragging", "");
    for (const card of this.cards.values()) card.button.setAttribute("data-queue-dragging", "");
    this.targetScroll = Math.max(
      0,
      Math.min(this.scrollWidth - this.clientWidth, drag.scroll - delta),
    );
    if (!this.frame) this.frame = requestAnimationFrame(this.animateScroll);
    event.preventDefault();
  };
  private animateScroll = (): void => {
    this.targetScroll = Math.max(
      0,
      Math.min(this.scrollWidth - this.clientWidth, this.targetScroll),
    );
    const distance = this.targetScroll - this.scrollLeft;
    const previous = this.scrollLeft;
    this.scrollLeft += Math.abs(distance) < 0.5 ? distance : distance * 0.3;
    this.frame =
      Math.abs(distance) < 0.5 || this.scrollLeft === previous
        ? 0
        : requestAnimationFrame(this.animateScroll);
  };
  private pointerUp = (event: PointerEvent): void => {
    if (!this.drag || event.pointerId !== this.drag.id) return;
    this.suppressClick = this.drag.moved && event.button === 0;
    if (
      this.drag.moved &&
      event.type === "pointerup" &&
      event.timeStamp - this.drag.lastTime < 100
    ) {
      this.targetScroll = Math.max(
        0,
        Math.min(this.scrollWidth - this.clientWidth, this.targetScroll + this.drag.velocity * 180),
      );
    }
    if (this.drag.moved && event.type === "pointerup") {
      const gap = parseFloat(getComputedStyle(this).columnGap) || 0;
      const step = (this.getBoundingClientRect().width - 5 * gap) / 6 + gap;
      this.targetScroll = Math.max(
        0,
        Math.min(this.scrollWidth - this.clientWidth, Math.round(this.targetScroll / step) * step),
      );
      if (!this.frame) this.frame = requestAnimationFrame(this.animateScroll);
    }
    if (this.hasPointerCapture(event.pointerId)) this.releasePointerCapture(event.pointerId);
    this.stopDrag();
  };
  private stopDrag(): void {
    this.drag = null;
    this.removeAttribute("data-dragging");
    for (const card of this.cards.values()) card.button.removeAttribute("data-queue-dragging");
    window.removeEventListener("pointermove", this.pointerMove);
    window.removeEventListener("pointerup", this.pointerUp);
    window.removeEventListener("pointercancel", this.pointerUp);
  }

  private renderWindow = (): void => {
    if (!this.clientWidth) return;
    const gap = parseFloat(getComputedStyle(this).columnGap) || 0;
    const cardWidth = (this.getBoundingClientRect().width - 5 * gap) / 6;
    const step = cardWidth + gap;
    const start = Math.max(0, Math.floor(this.scrollLeft / step) - 3);
    const end = Math.min(
      this.allItems.length,
      Math.ceil((this.scrollLeft + this.clientWidth) / step) + 3,
    );
    const changed = start !== this.renderedStart || end !== this.renderedEnd;
    if (changed) {
      this.renderCards(this.allItems.slice(start, end));
      this.renderedStart = start;
      this.renderedEnd = end;
    }
    this.leading.hidden = start === 0;
    this.leading.style.width = `${Math.max(0, start * step - gap)}px`;
    this.trailing.hidden = end === this.allItems.length;
    this.trailing.style.width = `${Math.max(0, (this.allItems.length - end) * step - gap)}px`;
    const viewport = this.getBoundingClientRect();
    for (const card of this.cards.values()) {
      const bounds = card.frame.getBoundingClientRect();
      card.button.tabStop = bounds.left >= viewport.left - 1 && bounds.right <= viewport.right + 1;
    }
    if (changed)
      this.dispatchEvent(
        new CustomEvent("queue-visible", {
          detail: this.allItems.slice(start, end).map((item) => item.id),
        }),
      );
  };
  private readonly cards = new Map<
    string,
    {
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
    this.renderedStart = -1;
    this.hidden = items.length === 0;
    if (activeId && activeId !== this.activeId && this.clientWidth) {
      const gap = parseFloat(getComputedStyle(this).columnGap) || 0;
      const step = (this.getBoundingClientRect().width - 5 * gap) / 6 + gap;
      const desiredRight = Math.min(items.length - 1, active + 1);
      const visibleRight = this.scrollLeft + this.clientWidth;
      if ((desiredRight + 1) * step - gap > visibleRight || active * step < this.scrollLeft) {
        this.targetScroll = Math.max(0, (desiredRight - 5) * step);
        if (!this.frame) this.frame = requestAnimationFrame(this.animateScroll);
      }
    }
    this.activeId = activeId;
    this.renderWindow();
  }

  private renderCards(items: QueueStripItem[]): void {
    const ids = new Set(items.map((item) => item.id));
    for (const [id, card] of this.cards) {
      if (!ids.has(id)) {
        card.frame.remove();
        this.cards.delete(id);
      }
    }
    for (const [index, item] of items.entries()) {
      let existing = this.cards.get(item.id);
      if (!existing) {
        const card = this.ownerDocument.createElement("div");
        card.className = "queue-strip-card";
        const image = this.ownerDocument.createElement("img");
        image.className = "queue-strip-image";
        image.alt = "";
        image.addEventListener("load", () => {
          const current = this.allItems.find((candidate) => candidate.id === item.id);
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
              if (this.allItems.find((candidate) => candidate.id === item.id)?.image !== url)
                return;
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
        existing = { frame: card, button, image, skeleton, title, artist };
        this.cards.set(item.id, existing);
      }
      existing.frame.toggleAttribute("data-active", item.active);
      existing.button.toggleAttribute("data-queue-dragging", Boolean(this.drag?.moved));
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
      const current = this.querySelectorAll(":scope > .queue-strip-card")[index];
      if (current !== existing.frame) {
        this.insertBefore(existing.frame, current ?? this.trailing);
      }
    }
    this.hidden = items.length === 0;
  }
}

customElements.define("bezdna-queue-strip", BezdnaQueueStrip);
