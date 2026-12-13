import "../../design/tokens.css";
import "./button.css";
import { cssTimeToMilliseconds } from "./css-time";
import { TooltipController, type BezdnaTooltip } from "./tooltip";
import { setValidatedAttribute, validateAttribute } from "./validation";

const sizes = ["compact"] as const;
const variants = ["icon", "icon-text", "close", "playback", "navigation", "queue"] as const;

export class BezdnaButton extends HTMLElement {
  static get observedAttributes(): string[] {
    return ["size", "variant"];
  }

  attributeChangedCallback(name: string, previous: string | null, value: string | null): void {
    validateAttribute(this, name, previous, value, name === "size" ? sizes : variants);
  }

  private readonly control = document.createElement("button");
  private tooltip: TooltipController | null = null;
  private pressTimer = 0;
  private preferTooltipAbove = false;

  constructor() {
    super();
    this.control.type = "button";
  }

  connectedCallback(): void {
    if (this.control.parentNode !== this) this.append(this.control);
    this.tooltip = new TooltipController(
      this.control,
      () => this.ownerDocument.createElement("bezdna-tooltip") as BezdnaTooltip,
      this.preferTooltipAbove,
    );
  }

  disconnectedCallback(): void {
    this.ownerDocument.defaultView?.clearTimeout(this.pressTimer);
    this.removeAttribute("data-preview");
    this.tooltip?.disconnect();
    this.tooltip = null;
  }

  animatePress(): void {
    const view = this.ownerDocument.defaultView;
    if (!view || this.control.disabled) return;
    view.clearTimeout(this.pressTimer);
    this.removeAttribute("data-preview");
    void this.offsetWidth;
    this.setAttribute("data-preview", "pressed");
    const timing = view.getComputedStyle(this).getPropertyValue("--motion-interaction");
    const durationMs = cssTimeToMilliseconds(timing);
    this.pressTimer = view.setTimeout(() => this.removeAttribute("data-preview"), durationMs);
  }

  set label(value: string) {
    if (this.control.getAttribute("aria-label") === value) return;
    this.control.setAttribute("aria-label", value);
    this.tooltip?.update();
  }

  set tooltipAbove(value: boolean) {
    this.preferTooltipAbove = value;
    if (this.tooltip) {
      this.tooltip.disconnect();
      this.tooltip = new TooltipController(
        this.control,
        () => this.ownerDocument.createElement("bezdna-tooltip") as BezdnaTooltip,
        value,
      );
    }
  }

  set danger(value: boolean) {
    this.toggleAttribute("data-danger", value);
  }

  set disabled(value: boolean) {
    if (this.control.disabled === value) return;
    this.control.disabled = value;
    if (value) this.tooltip?.dismiss();
  }

  set tabStop(value: boolean) {
    this.control.tabIndex = value ? 0 : -1;
  }

  set pressed(value: boolean) {
    this.control.setAttribute("aria-pressed", String(value));
  }

  set rounded(value: boolean) {
    this.toggleAttribute("rounded", value);
  }

  set shortcut(value: string) {
    if (this.control.getAttribute("aria-keyshortcuts") === value) return;
    this.control.setAttribute("aria-keyshortcuts", value);
    this.tooltip?.update();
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
}

customElements.define("bezdna-button", BezdnaButton);
