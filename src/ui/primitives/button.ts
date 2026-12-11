import "../../design/tokens.css";
import "./button.css";
import { claimTooltip, releaseTooltip, type BezdnaTooltip } from "./tooltip";
import { setValidatedAttribute, validateAttribute } from "./validation";

const sizes = ["compact"] as const;
const variants = ["icon", "icon-text", "close"] as const;

export class BezdnaButton extends HTMLElement {
  static get observedAttributes(): string[] {
    return ["size", "variant"];
  }

  attributeChangedCallback(name: string, previous: string | null, value: string | null): void {
    validateAttribute(this, name, previous, value, name === "size" ? sizes : variants);
  }

  private readonly control = document.createElement("button");
  private tooltip: BezdnaTooltip | null = null;
  private tooltipTimer = 0;

  constructor() {
    super();
    this.control.type = "button";
  }

  connectedCallback(): void {
    if (this.control.parentNode !== this) this.append(this.control);
    this.control.addEventListener("pointerenter", this.onPointerEnter);
    this.control.addEventListener("pointerleave", this.onPointerLeave);
    this.control.addEventListener("focus", this.onFocus);
    this.control.addEventListener("blur", this.hideTooltip);
    this.control.addEventListener("click", this.hideTooltip);
    this.ownerDocument.addEventListener("keydown", this.onKeyDown);
    this.ownerDocument.defaultView?.addEventListener("resize", this.hideTooltip);
    this.ownerDocument.addEventListener("scroll", this.hideTooltip, true);
  }

  disconnectedCallback(): void {
    this.hideTooltip();
    this.control.removeEventListener("pointerenter", this.onPointerEnter);
    this.control.removeEventListener("pointerleave", this.onPointerLeave);
    this.control.removeEventListener("focus", this.onFocus);
    this.control.removeEventListener("blur", this.hideTooltip);
    this.control.removeEventListener("click", this.hideTooltip);
    this.ownerDocument.removeEventListener("keydown", this.onKeyDown);
    this.ownerDocument.defaultView?.removeEventListener("resize", this.hideTooltip);
    this.ownerDocument.removeEventListener("scroll", this.hideTooltip, true);
  }

  set label(value: string) {
    this.control.setAttribute("aria-label", value);
    if (this.tooltip) this.tooltip.value = value;
  }

  set pressed(value: boolean) {
    this.control.setAttribute("aria-pressed", String(value));
  }

  set shortcut(value: string) {
    this.control.setAttribute("aria-keyshortcuts", value);
    if (this.tooltip) this.tooltip.shortcuts = value;
  }

  set size(value: string) {
    setValidatedAttribute(this, "size", value, sizes);
  }

  set variant(value: string) {
    setValidatedAttribute(this, "variant", value, variants);
  }

  set content(nodes: Node[]) {
    this.control.replaceChildren(...nodes);
  }

  private readonly showTooltip = (): void => {
    const text = this.control.getAttribute("aria-label");
    const view = this.ownerDocument.defaultView;
    const root = this.ownerDocument.documentElement;
    if (
      !text ||
      !view ||
      !this.isConnected ||
      this.tooltip ||
      root.hasAttribute("data-no-tooltips") ||
      root.hasAttribute("data-layout-inspector-active")
    )
      return;
    claimTooltip(this.ownerDocument, this.hideTooltip);
    const tooltip = this.ownerDocument.createElement("bezdna-tooltip") as BezdnaTooltip;
    tooltip.value = text;
    tooltip.shortcuts = this.control.getAttribute("aria-keyshortcuts") ?? "";
    tooltip.setAttribute("aria-hidden", "true");
    tooltip.setAttribute("data-floating", "");
    tooltip.addEventListener("pointerenter", () => view.clearTimeout(this.tooltipTimer));
    tooltip.addEventListener("pointerleave", this.hideTooltip);
    this.ownerDocument.body.append(tooltip);
    this.tooltip = tooltip;
    const anchor = this.control.getBoundingClientRect();
    const bounds = tooltip.getBoundingClientRect();
    const margin = 8;
    const left = Math.max(
      margin,
      Math.min(
        anchor.left + (anchor.width - bounds.width) / 2,
        view.innerWidth - bounds.width - margin,
      ),
    );
    const below = anchor.bottom + margin;
    const top =
      below + bounds.height <= view.innerHeight - margin
        ? below
        : Math.max(margin, anchor.top - bounds.height - margin);
    tooltip.style.left = `${left}px`;
    tooltip.style.top = `${top}px`;
  };

  private readonly hideTooltip = (): void => {
    this.ownerDocument.defaultView?.clearTimeout(this.tooltipTimer);
    this.tooltip?.remove();
    this.tooltip = null;
    releaseTooltip(this.ownerDocument, this.hideTooltip);
  };

  private readonly onPointerEnter = (event: PointerEvent): void => {
    if (event.pointerType === "touch") return;
    this.tooltipTimer = this.ownerDocument.defaultView?.setTimeout(this.showTooltip, 400) ?? 0;
  };

  private readonly onPointerLeave = (event: PointerEvent): void => {
    if (event.relatedTarget === this.tooltip) return;
    this.ownerDocument.defaultView?.clearTimeout(this.tooltipTimer);
    this.tooltipTimer = this.ownerDocument.defaultView?.setTimeout(this.hideTooltip, 120) ?? 0;
  };

  private readonly onFocus = (): void => {
    if (this.control.matches(":focus-visible")) this.showTooltip();
  };

  private readonly onKeyDown = (event: KeyboardEvent): void => {
    if (event.key === "Escape") this.hideTooltip();
  };
}

customElements.define("bezdna-button", BezdnaButton);
