import "../../design/typography.css";
import "./tooltip.css";
import { formatShortcut } from "./shortcut-format";
import { cssTimeToMilliseconds } from "./css-time";

export class BezdnaTooltip extends HTMLElement {
  private label = "";
  private keys = "";
  private secondary = "";

  connectedCallback(): void {
    this.setAttribute("role", "tooltip");
    this.classList.add("translucent-blur");
  }

  set value(value: string) {
    if (this.label === value) return;
    this.label = value;
    this.secondary = "";
    this.render();
  }

  setPreview(value: string, shortcuts: string, secondary = ""): void {
    this.secondary = secondary;
    if (this.keys !== shortcuts) {
      this.keys = shortcuts;
      this.label = value;
      this.render();
      return;
    }
    this.label = value;
    const label = this.firstElementChild?.firstElementChild;
    if (label) this.renderLabel(label);
    else this.render();
  }

  set shortcuts(value: string) {
    if (this.keys === value) return;
    this.keys = value;
    this.render();
  }

  private renderLabel(label: Element): void {
    label.textContent = this.label;
    if (this.secondary) {
      const secondary = this.ownerDocument.createElement("span");
      secondary.setAttribute("data-secondary", "");
      secondary.textContent = this.secondary;
      label.append(secondary);
    }
  }

  private render(): void {
    const content = this.ownerDocument.createElement("span");
    content.className = "text-appear";
    const label = this.ownerDocument.createElement("span");
    this.renderLabel(label);
    content.append(label);
    for (const shortcut of this.keys.trim().split(/\s+/).filter(Boolean)) {
      const key = this.ownerDocument.createElement("kbd");
      key.textContent = formatShortcut(shortcut);
      content.append(key);
    }
    this.replaceChildren(content);
  }
}

customElements.define("bezdna-tooltip", BezdnaTooltip);

const active = new WeakMap<Document, TooltipController>();
const fadingActive = new WeakMap<Document, { remove: () => void }>();

export function dismissActiveTooltip(doc: Document): void {
  active.get(doc)?.dismiss();
}

/** Connects an anchor with tooltip text from its accessible label and shortcut attributes. */
export class TooltipController {
  private tooltip: BezdnaTooltip | null = null;
  private timer = 0;
  private readonly fading = new Map<BezdnaTooltip, number>();
  private readonly doc: Document;
  private readonly view: Window;
  private preview: { value: string; shortcuts: string; x: number; secondary: string } | null = null;

  constructor(
    private readonly anchor: HTMLElement,
    private readonly createTooltip: () => BezdnaTooltip,
    private readonly preferAbove = false,
  ) {
    this.doc = anchor.ownerDocument;
    this.view = this.doc.defaultView!;
    anchor.addEventListener("pointerenter", this.enter);
    anchor.addEventListener("pointerleave", this.leave);
    anchor.addEventListener("focus", this.focus);
    anchor.addEventListener("blur", this.hide);
  }

  setPreview(value: string, shortcuts: string, x: number, secondary = ""): void {
    this.preview = { value, shortcuts, x, secondary };
    if (!this.tooltip) return;
    this.tooltip.setPreview(value, shortcuts, secondary);
    this.position(this.tooltip);
  }

  update(): void {
    if (!this.tooltip) return;
    this.tooltip.value = this.anchor.getAttribute("aria-label") ?? "";
    this.tooltip.shortcuts = this.anchor.getAttribute("aria-keyshortcuts") ?? "";
    this.position(this.tooltip);
  }

  dismiss(): void {
    this.hide();
  }

  disconnect(): void {
    this.hide();
    if (this.fading.size) fadingActive.get(this.doc)?.remove();
    for (const [tooltip, timer] of this.fading) {
      this.view.clearTimeout(timer);
      tooltip.remove();
    }
    this.fading.clear();
    this.anchor.removeEventListener("pointerenter", this.enter);
    this.anchor.removeEventListener("pointerleave", this.leave);
    this.anchor.removeEventListener("focus", this.focus);
    this.anchor.removeEventListener("blur", this.hide);
  }

  private clearTimer(): void {
    this.view.clearTimeout(this.timer);
    this.timer = 0;
  }

  private claim(): void {
    fadingActive.get(this.doc)?.remove();
    const previous = active.get(this.doc);
    if (previous === this) return;
    previous?.hide();
    fadingActive.get(this.doc)?.remove();
    active.set(this.doc, this);
    this.doc.addEventListener("keydown", this.keydown);
    this.doc.addEventListener("scroll", this.onScroll, true);
    this.view.addEventListener("resize", this.hide);
  }

  private readonly show = (): void => {
    this.clearTimer();
    const root = this.doc.documentElement;
    const text = this.preview?.value ?? this.anchor.getAttribute("aria-label");
    if (
      !text ||
      !this.anchor.isConnected ||
      root.hasAttribute("data-no-tooltips") ||
      root.hasAttribute("data-layout-inspector-active")
    ) {
      this.hide();
      return;
    }
    if (this.tooltip) return;
    this.claim();
    const tooltip = this.createTooltip();
    tooltip.value = text;
    if (this.preview) tooltip.setPreview(text, this.preview.shortcuts, this.preview.secondary);
    else tooltip.shortcuts = this.anchor.getAttribute("aria-keyshortcuts") ?? "";
    tooltip.setAttribute("aria-hidden", "true");
    tooltip.setAttribute("data-floating", "");
    tooltip.addEventListener("pointerenter", this.clearPending);
    tooltip.addEventListener("pointerleave", this.hide);
    const dialog = this.anchor.closest("dialog:modal");
    (dialog ?? this.doc.body).append(tooltip);
    this.tooltip = tooltip;
    this.position(tooltip);
  };

  private position(tooltip: BezdnaTooltip): void {
    const anchor = this.anchor.getBoundingClientRect();
    // Reset the old horizontal position before measuring a tooltip whose contents may have changed.
    tooltip.style.left = `${0}px`;
    const bounds = tooltip.getBoundingClientRect();
    const margin = parseFloat(
      this.view.getComputedStyle(tooltip).getPropertyValue("--primitive-space-2"),
    );
    const left = Math.max(
      margin,
      Math.min(
        (this.preview?.x ?? anchor.left + anchor.width / 2) - bounds.width / 2,
        this.view.innerWidth - bounds.width - margin,
      ),
    );
    const below = anchor.bottom + margin;
    const above = anchor.top - bounds.height - margin;
    const top =
      this.preferAbove && above >= margin
        ? above
        : below + bounds.height <= this.view.innerHeight - margin
          ? below
          : Math.max(margin, above);
    tooltip.style.left = `${left}px`;
    tooltip.style.top = `${top}px`;
  }

  private readonly hide = (): void => {
    this.clearTimer();
    const tooltip = this.tooltip;
    this.tooltip = null;
    if (tooltip) {
      const reducedMotion = this.view.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
      const duration = reducedMotion
        ? 0
        : cssTimeToMilliseconds(
            this.view.getComputedStyle(tooltip).getPropertyValue("--motion-interaction") ?? "",
          );
      if (duration > 0) {
        fadingActive.get(this.doc)?.remove();
        tooltip.setAttribute("data-hiding", "");
        const remove = (): void => {
          this.view.clearTimeout(timer);
          tooltip.remove();
          this.fading.delete(tooltip);
          if (fadingActive.get(this.doc)?.remove === remove) fadingActive.delete(this.doc);
        };
        const timer = this.view.setTimeout(remove, duration);
        this.fading.set(tooltip, timer);
        fadingActive.set(this.doc, { remove });
      } else tooltip.remove();
    }
    this.preview = null;
    if (active.get(this.doc) !== this) return;
    active.delete(this.doc);
    this.doc.removeEventListener("keydown", this.keydown);
    this.doc.removeEventListener("scroll", this.onScroll, true);
    this.view.removeEventListener("resize", this.hide);
  };

  private readonly onScroll = (): void => {
    if (
      !this.anchor.isConnected ||
      !this.anchor.matches(":hover") ||
      this.anchor.matches(":disabled")
    ) {
      this.hide();
      return;
    }
    if (this.tooltip) this.position(this.tooltip);
  };

  private readonly clearPending = (): void => this.clearTimer();

  private readonly enter = (event: PointerEvent): void => {
    if (event.pointerType === "touch" || this.anchor.matches(":disabled")) return;
    this.clearTimer();
    this.claim();
    if (this.tooltip) return;
    const delay = parseFloat(
      this.view.getComputedStyle(this.anchor).getPropertyValue("--tooltip-show-delay"),
    );
    this.timer = this.view.setTimeout(this.show, delay);
  };

  private readonly leave = (event: PointerEvent): void => {
    if (event.pointerType === "touch" || event.relatedTarget === this.tooltip) return;
    this.clearTimer();
    const delay = parseFloat(
      this.view.getComputedStyle(this.anchor).getPropertyValue("--tooltip-hide-delay"),
    );
    this.timer = this.view.setTimeout(this.hide, delay);
  };

  private readonly focus = (): void => {
    if (this.anchor.matches(":focus-visible")) {
      this.claim();
      this.show();
    }
  };

  private readonly keydown = (event: KeyboardEvent): void => {
    if (event.key === "Escape") this.hide();
  };
}
