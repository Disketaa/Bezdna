import "../../design/typography.css";
import "./tooltip.css";

export class BezdnaTooltip extends HTMLElement {
  private label = "";
  private keys = "";

  connectedCallback(): void {
    this.setAttribute("role", "tooltip");
  }

  set value(value: string) {
    this.label = value;
    this.render();
  }

  set shortcuts(value: string) {
    this.keys = value;
    this.render();
  }

  private render(): void {
    const content = this.ownerDocument.createElement("span");
    const label = this.ownerDocument.createElement("span");
    label.textContent = this.label;
    content.append(label);
    for (const shortcut of this.keys.trim().split(/\s+/).filter(Boolean)) {
      const key = this.ownerDocument.createElement("kbd");
      key.textContent = shortcut
        .split("+")
        .map((part) => (part === "Control" ? "Ctrl" : part))
        .join(" + ");
      content.append(key);
    }
    this.replaceChildren(content);
  }
}

customElements.define("bezdna-tooltip", BezdnaTooltip);

const active = new WeakMap<Document, TooltipController>();

/** Connects an anchor with tooltip text from its accessible label and shortcut attributes. */
export class TooltipController {
  private tooltip: BezdnaTooltip | null = null;
  private timer = 0;
  private readonly doc: Document;
  private readonly view: Window;

  constructor(
    private readonly anchor: HTMLElement,
    private readonly createTooltip: () => BezdnaTooltip,
  ) {
    this.doc = anchor.ownerDocument;
    this.view = this.doc.defaultView!;
    anchor.addEventListener("pointerenter", this.enter);
    anchor.addEventListener("pointerleave", this.leave);
    anchor.addEventListener("focus", this.focus);
    anchor.addEventListener("blur", this.hide);
    anchor.addEventListener("click", this.hide);
  }

  update(): void {
    if (!this.tooltip) return;
    this.tooltip.value = this.anchor.getAttribute("aria-label") ?? "";
    this.tooltip.shortcuts = this.anchor.getAttribute("aria-keyshortcuts") ?? "";
  }

  disconnect(): void {
    this.hide();
    this.anchor.removeEventListener("pointerenter", this.enter);
    this.anchor.removeEventListener("pointerleave", this.leave);
    this.anchor.removeEventListener("focus", this.focus);
    this.anchor.removeEventListener("blur", this.hide);
    this.anchor.removeEventListener("click", this.hide);
  }

  private clearTimer(): void {
    this.view.clearTimeout(this.timer);
    this.timer = 0;
  }

  private claim(): void {
    const previous = active.get(this.doc);
    if (previous === this) return;
    previous?.hide();
    active.set(this.doc, this);
    this.doc.addEventListener("keydown", this.keydown);
    this.doc.addEventListener("scroll", this.hide, true);
    this.view.addEventListener("resize", this.hide);
  }

  private readonly show = (): void => {
    this.clearTimer();
    const root = this.doc.documentElement;
    const text = this.anchor.getAttribute("aria-label");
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
    tooltip.shortcuts = this.anchor.getAttribute("aria-keyshortcuts") ?? "";
    tooltip.setAttribute("aria-hidden", "true");
    tooltip.setAttribute("data-floating", "");
    tooltip.addEventListener("pointerenter", this.clearPending);
    tooltip.addEventListener("pointerleave", this.hide);
    const dialog = this.anchor.closest("dialog:modal");
    (dialog ?? this.doc.body).append(tooltip);
    this.tooltip = tooltip;
    const anchor = this.anchor.getBoundingClientRect();
    const bounds = tooltip.getBoundingClientRect();
    const margin = parseFloat(
      this.view.getComputedStyle(tooltip).getPropertyValue("--primitive-space-2"),
    );
    const left = Math.max(
      margin,
      Math.min(
        anchor.left + (anchor.width - bounds.width) / 2,
        this.view.innerWidth - bounds.width - margin,
      ),
    );
    const below = anchor.bottom + margin;
    const top =
      below + bounds.height <= this.view.innerHeight - margin
        ? below
        : Math.max(margin, anchor.top - bounds.height - margin);
    tooltip.style.left = `${left}px`;
    tooltip.style.top = `${top}px`;
  };

  private readonly hide = (): void => {
    this.clearTimer();
    this.tooltip?.remove();
    this.tooltip = null;
    if (active.get(this.doc) !== this) return;
    active.delete(this.doc);
    this.doc.removeEventListener("keydown", this.keydown);
    this.doc.removeEventListener("scroll", this.hide, true);
    this.view.removeEventListener("resize", this.hide);
  };

  private readonly clearPending = (): void => this.clearTimer();

  private readonly enter = (event: PointerEvent): void => {
    if (event.pointerType === "touch") return;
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
